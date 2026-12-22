use std::time::{Duration, Instant};

use eggmail_server::tls::acme::cloudflare::CloudflareRecords;
use eggmail_server::tls::acme::error::AcmeError;
use eggmail_testkit::{LoopbackHttp, http_response};
use serde_json::{Value, json};

use crate::fake_cloudflare::{
    CREATE, DELETE, FIRST_RETRY, FakeCloudflare, LIST, TOKEN, TokenRights, ZONES, asking_to_wait, envelope,
    http_client, refusal,
};
use crate::settings_rig::valid;
use crate::stores::only;

const ZONE: &str = "example.com";
const NAME: &str = "_acme-challenge.example.com";

async fn refused(records: &CloudflareRecords, name: &str) -> AcmeError {
    records.create(name, "value").await.expect_err("the record is refused")
}

#[tokio::test]
async fn a_record_goes_into_the_most_specific_zone_of_the_account() {
    for (host, expected_zone) in [
        ("example.com", "example.com"),
        ("mx.example.com", "example.com"),
        ("a.b.example.com", "example.com"),
        ("sub.example.com", "sub.example.com"),
        ("mx.sub.example.com", "sub.example.com"),
        ("deep.mx.sub.example.com", "sub.example.com"),
        ("xn--bcher-kva.example.com", "example.com"),
    ] {
        let cloudflare = FakeCloudflare::with_zone("example.com").await;
        cloudflare.add_zone("sub.example.com");
        cloudflare.add_zone("com");
        let name = format!("_acme-challenge.{host}");
        let handle = cloudflare.records().create(&name, "value-1").await.expect("the record is created");
        let record = only(cloudflare.records_in(expected_zone));
        assert_eq!((record.name.as_str(), record.content.as_str()), (name.as_str(), "value-1"));
        assert_eq!(handle, format!("{}/{}", cloudflare.zone_id(expected_zone), record.id));
    }
}

#[tokio::test]
async fn the_zone_is_looked_up_from_the_most_specific_name_upwards_and_remembered() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    records.create("_acme-challenge.mx.sub.example.com", "one").await.expect("the record is created");
    let paths = || cloudflare.calls_of(ZONES).into_iter().map(|call| call.path).collect::<Vec<_>>();
    let asked = ["mx.sub.example.com", "sub.example.com", "example.com"];
    assert_eq!(paths(), asked.map(|name| format!("/client/v4/zones?name={name}&status=active")));

    records.create(NAME, "two").await.expect("the record is created");
    assert_eq!(paths().len(), 3);
}

#[tokio::test]
async fn a_name_is_stored_in_lower_case_without_its_trailing_dot() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    cloudflare.records().create("_ACME-Challenge.MX.Example.COM.", "v").await.expect("the record is created");
    assert_eq!(only(cloudflare.records_in(ZONE)).name, "_acme-challenge.mx.example.com");
}

#[tokio::test]
async fn a_name_without_an_active_visible_zone_is_refused_by_name() {
    let cloudflare = FakeCloudflare::start().await;
    let pending = cloudflare.add_zone_with_status("pending.test", "pending");
    cloudflare.add_zone("hidden.test");
    cloudflare.add_token("scoped", TokenRights { only_zone: Some(pending), ..TokenRights::default() });
    for (host, token) in [("mx.nowhere.test", TOKEN), ("mx.pending.test", TOKEN), ("mx.hidden.test", "scoped")] {
        let name = format!("_acme-challenge.{host}");
        let error = refused(&cloudflare.records_with(token).expect("a token"), &name).await;
        let expected = format!("no active zone found for {name} (does the API token have access?)");
        assert!(error.message.contains(&expected), "{error}");
    }

    assert_eq!(cloudflare.record_count(), 0);
}

#[tokio::test]
async fn only_a_zone_of_exactly_the_asked_name_is_used() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let other = envelope(json!([{ "id": "deadbeef", "name": "other.test", "status": "active" }]));
    cloudflare.answer(ZONES, 3, Some(http_response(200, &other.to_string())));
    let error = refused(&cloudflare.records(), "_acme-challenge.mx.example.com").await;
    assert!(error.message.contains("no active zone found"), "{error}");
    assert_eq!(cloudflare.record_count(), 0);
}

#[tokio::test]
async fn a_remembered_zone_that_is_gone_is_looked_up_again_next_time() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    records.create(NAME, "first").await.expect("the record is created");
    cloudflare.fail(CREATE, 1, 404, 7003, "Could not route to the zone");
    let error = refused(&records, NAME).await;
    assert!(error.message.contains("HTTP 404") && error.message.contains("7003"), "{error}");

    let lookups = cloudflare.count(ZONES);
    records.create(NAME, "third").await.expect("the record is created");
    assert!(cloudflare.count(ZONES) > lookups);
}

#[tokio::test]
async fn every_request_carries_the_token_and_the_record_has_a_short_lifetime() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    let handle = records.create(NAME, "the-digest").await.expect("the record is created");
    records.delete(&handle).await.expect("the record is deleted");
    let expected = format!("Bearer {TOKEN}");
    assert!(cloudflare.calls().iter().all(|call| call.authorization.as_deref() == Some(expected.as_str())));
    let created = only(cloudflare.calls_of(CREATE)).body;
    assert_eq!(created, json!({ "type": "TXT", "name": NAME, "content": "the-digest", "ttl": 60 }));
    assert_eq!(cloudflare.record_count(), 0);
}

#[tokio::test]
async fn several_values_at_one_name_are_deleted_one_at_a_time() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    let wildcard = records.create(NAME, "wildcard").await.expect("the record is created");
    let base = records.create(NAME, "base").await.expect("the record is created");
    assert_ne!(wildcard, base);
    records.delete(&wildcard).await.expect("the record is deleted");
    assert_eq!(cloudflare.resolver()(NAME), ["base"]);
    records.delete(&base).await.expect("the record is deleted");
    assert_eq!(cloudflare.record_count(), 0);
}

#[tokio::test]
async fn deleting_a_record_that_is_gone_is_no_error() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    let handle = records.create(NAME, "v").await.expect("the record is created");
    for _ in 0..3 {
        records.delete(&handle).await.expect("gone is as good as deleted");
    }

    let statuses: Vec<_> = cloudflare.calls_of(DELETE).iter().map(|call| call.status).collect();
    assert_eq!(statuses, [200, 404, 404]);
}

#[tokio::test]
async fn a_damaged_handle_sends_nothing() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    for handle in [
        "",
        "no-slash",
        "/record-only",
        "zone-only/",
        "a/../../zones",
        "zone/rec?x=1",
        "zone/rec/extra",
        "zo ne/rec",
    ] {
        let error = records.delete(handle).await.expect_err("the handle is refused");
        assert!(error.message.contains("handle is damaged"), "{handle}: {error}");
    }

    assert_eq!(cloudflare.calls().len(), 0);
}

#[tokio::test]
async fn an_identical_record_is_adopted_and_deleted_with_the_order() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    cloudflare.limit_pages_to(2);
    for number in 0..5 {
        cloudflare.add_record(ZONE, NAME, &format!("other-{number}"));
    }

    let leftover = cloudflare.add_record(ZONE, NAME, "same-digest");
    let records = cloudflare.records();
    let handle = records.create(NAME, "same-digest").await.expect("the record is adopted");
    assert_eq!(handle, format!("{}/{leftover}", cloudflare.zone_id(ZONE)));
    assert_eq!((cloudflare.record_count(), cloudflare.count(LIST)), (6, 3));
    records.delete(&handle).await.expect("the record is deleted");
    assert_eq!(cloudflare.record_count(), 5);
}

#[tokio::test]
async fn a_change_whose_answer_was_lost_is_repeated_safely() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    cloudflare.lose_answer(CREATE);
    let handle = records.create(NAME, "v").await.expect("the repeated call adopts the record");
    assert!(handle.ends_with(&only(cloudflare.records_in(ZONE)).id));

    cloudflare.lose_answer(DELETE);
    records.delete(&handle).await.expect("the repeated call finds nothing left");
    assert_eq!((cloudflare.record_count(), cloudflare.count(DELETE)), (0, 2));
}

#[tokio::test]
async fn a_token_without_the_needed_rights_fails_with_the_words_of_cloudflare() {
    let no_dns = TokenRights { edits_dns: false, ..TokenRights::default() };
    let no_zones = TokenRights { reads_zones: false, ..TokenRights::default() };
    for (token, rights, expected) in [
        ("mistyped", None, ["could not look up the zone (HTTP 403", "9109: Invalid access token", "Zone:Read"]),
        ("dns-only", Some(no_zones), ["could not look up the zone (HTTP 403", "9109: Unauthorized", "Zone:Read"]),
        ("read-only", Some(no_dns), ["could not create the TXT record (HTTP 403", "10000: Authentication", "error"]),
    ] {
        let cloudflare = FakeCloudflare::with_zone(ZONE).await;
        if let Some(rights) = rights {
            cloudflare.add_token(token, rights);
        }

        let error = refused(&cloudflare.records_with(token).expect("a token"), NAME).await;
        assert!(expected.iter().all(|part| error.message.contains(part)), "{token}: {error}");
        assert!(!error.message.contains(token) && !error.is_temporary(), "{token}: {error}");
        assert_eq!((cloudflare.count(ZONES), cloudflare.record_count()), (1, 0), "{token}");
    }
}

#[tokio::test]
async fn up_to_three_errors_are_reported_as_short_printable_text() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    let errors: Vec<Value> = [(9005, "first"), (9006, "second"), (9007, "third"), (9008, "fourth")]
        .into_iter()
        .map(|(code, message)| json!({ "code": code, "message": message }))
        .collect();
    let failed = json!({ "success": false, "errors": errors, "result": { "id": "abc" } }).to_string();
    for status in [400, 200] {
        cloudflare.answer(CREATE, 1, Some(http_response(status, &failed)));
        let error = refused(&records, NAME).await;
        let expected = format!("(HTTP {status}, 9005: first; 9006: second; 9007: third)");
        assert!(error.message.contains(&expected) && !error.is_temporary(), "{error}");
    }

    let long = format!("line one\r\nline two\u{7} \u{e9} Bearer {TOKEN} {}", "x".repeat(5000));
    cloudflare.fail(CREATE, 1, 400, 1, &long);
    let message = refused(&records, NAME).await.message;
    assert!(message.chars().all(|c| matches!(c, ' '..='~')) && message.len() < 600, "{message}");
    assert!(message.contains("[token]") && !message.contains(TOKEN), "{message}");
}

#[tokio::test]
async fn the_token_does_not_follow_a_redirect() {
    let elsewhere = LoopbackHttp::answering(http_response(200, "{}")).await;
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let location = format!("\r\nLocation: {}\r\n", elsewhere.url("/stolen"));
    let redirect = http_response(302, "").replacen("\r\n", &location, 1);
    cloudflare.answer(ZONES, 3, Some(redirect));
    refused(&cloudflare.records(), NAME).await;
    let authorization = format!("Bearer {TOKEN}");
    assert!(cloudflare.calls().iter().all(|call| call.authorization.as_ref() == Some(&authorization)));
    assert_eq!(elsewhere.connections(), 0);
}

#[tokio::test]
async fn a_temporary_failure_is_repeated_with_growing_waits() {
    for status in [429, 500, 502, 503, 504] {
        let cloudflare = FakeCloudflare::with_zone(ZONE).await;
        cloudflare.fail(ZONES, 2, status, 971, "Later");
        let started = Instant::now();
        cloudflare.records().create(NAME, "v").await.expect("the third attempt succeeds");
        assert!(started.elapsed() >= FIRST_RETRY * 3, "{status}: {:?}", started.elapsed());
        assert_eq!((cloudflare.count(ZONES), cloudflare.record_count()), (3, 1), "{status}");
    }
}

#[tokio::test]
async fn a_failure_that_stays_is_temporary_after_three_attempts() {
    let garbage = Some("nonsense\r\n\r\n".to_owned());
    for (route, answer, expected) in [
        (ZONES, Some(refusal(429, 971, "Rate limited")), "HTTP 429, 971: Rate limited"),
        (CREATE, Some(refusal(500, 0, "Internal Server Error")), "could not create the TXT record (HTTP 500"),
        (ZONES, Some(http_response(502, "<html>502</html>")), "the answer was not a Cloudflare JSON envelope"),
        (ZONES, None, "could not look up the zone: no answer in time"),
        (ZONES, garbage, "could not look up the zone: "),
    ] {
        let cloudflare = FakeCloudflare::with_zone(ZONE).await;
        cloudflare.answer(route, 3, answer);
        let error = refused(&cloudflare.records(), NAME).await;
        assert!(error.message.contains(expected) && error.is_temporary(), "{expected}: {error}");
        assert!(!error.message.contains("<html>"), "{error}");
        assert_eq!(cloudflare.count(route), 3, "{expected}");
    }
}

#[tokio::test]
async fn a_short_wait_cloudflare_asks_for_is_kept() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    cloudflare.answer(ZONES, 1, Some(asking_to_wait(&refusal(429, 971, "Rate limited"), 1)));
    let started = Instant::now();
    cloudflare.records().create(NAME, "v").await.expect("the second attempt succeeds");
    assert!(started.elapsed() >= Duration::from_secs(1), "{:?}", started.elapsed());
}

#[tokio::test]
async fn a_long_wait_ends_the_call_and_is_passed_on() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    cloudflare.answer(ZONES, 1, Some(asking_to_wait(&refusal(429, 971, "Rate limited"), 300)));
    let error = refused(&cloudflare.records(), NAME).await;
    assert_eq!(error.retry_after, Some(Duration::from_secs(300)));
    assert!(error.message.contains("asks to wait 300 seconds") && error.is_temporary(), "{error}");
    assert_eq!(cloudflare.count(ZONES), 1);
}

#[tokio::test]
async fn an_answer_that_is_no_envelope_is_never_taken_for_a_zone() {
    let too_large = format!("{{\"success\":true,\"result\":[],\"padding\":\"{}\"}}", "x".repeat(2 * 1024 * 1024));
    for body in ["", "{\"success\":true,\"result\":[", "null", "[]", "\"text\"", &too_large] {
        let cloudflare = FakeCloudflare::with_zone(ZONE).await;
        cloudflare.answer(ZONES, 1, Some(http_response(200, body)));
        let error = refused(&cloudflare.records(), NAME).await;
        let expected = "could not look up the zone (HTTP 200, the answer was not a Cloudflare JSON envelope)";
        assert!(error.message.contains(expected), "{error}");
        assert_eq!(cloudflare.record_count(), 0);
    }
}

#[tokio::test]
async fn a_created_record_without_a_usable_id_is_a_failure() {
    for body in [
        "{}",
        "{\"success\":true,\"result\":null}",
        "{\"success\":true,\"result\":{}}",
        "{\"success\":true,\"result\":{\"id\":12}}",
        "{\"success\":true,\"result\":{\"id\":\"../../zones\"}}",
        "{\"success\":true,\"result\":[1,2]}",
    ] {
        let cloudflare = FakeCloudflare::with_zone(ZONE).await;
        cloudflare.answer(CREATE, 1, Some(http_response(200, body)));
        let error = refused(&cloudflare.records(), NAME).await;
        assert!(error.message.contains("the answer has no record id"), "{body}: {error}");
    }
}

#[tokio::test]
async fn a_refused_deletion_is_an_error() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    let records = cloudflare.records();
    let handle = records.create(NAME, "v").await.expect("the record is created");
    cloudflare.fail(DELETE, 1, 403, 10000, "Authentication error");
    let error = records.delete(&handle).await.expect_err("the deletion is refused");
    assert!(error.message.contains("could not delete the TXT record (HTTP 403"), "{error}");
    assert_eq!(cloudflare.record_count(), 1);
}

#[tokio::test]
async fn blanks_around_a_pasted_token_do_no_harm() {
    let cloudflare = FakeCloudflare::with_zone(ZONE).await;
    for (number, pasted) in [format!("{TOKEN}\n"), format!("  {TOKEN}\r\n"), format!("\t{TOKEN}")].iter().enumerate() {
        let records = cloudflare.records_with(pasted).expect("the token can be sent");
        records.create(NAME, &number.to_string()).await.expect("the record is created");
    }
}

#[tokio::test]
async fn a_token_that_cannot_be_sent_is_refused_without_repeating_it() {
    let cloudflare = FakeCloudflare::start().await;
    for token in ["", "   ", "two words", "inner\nnewline-secret-part", "n\u{e4}rrow-secret-token"] {
        let message = cloudflare.records_with(token).err().expect("the token is refused").message;
        assert!(message.contains("Acme:CloudflareApiToken"), "{message}");
        assert!(!message.contains("secret") && !message.contains("two words"), "{message}");
    }
}

#[tokio::test]
async fn the_token_comes_from_the_settings_or_from_a_file() {
    let of = |values: &[(&str, &str)]| CloudflareRecords::of_settings(&valid(values).acme, http_client());
    assert!(of(&[]).expect("no token is fine").is_none());
    assert!(of(&[("Acme:CloudflareApiToken", TOKEN)]).expect("a token").is_some());

    let directory = tempfile::tempdir().expect("a temporary folder");
    let file = directory.path().join("token");
    let path = file.to_str().expect("a printable path");
    let missing = of(&[("Acme:CloudflareApiTokenFile", path)]).err().expect("the file is missing");
    assert!(missing.message.contains("Acme:CloudflareApiTokenFile") && missing.message.contains("cannot be read"));
    std::fs::write(&file, format!("{TOKEN}\n")).expect("the file is written");
    assert!(of(&[("Acme:CloudflareApiTokenFile", path)]).expect("a token").is_some());
}
