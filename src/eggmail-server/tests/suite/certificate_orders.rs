use std::time::{Duration, Instant};

use eggmail_http_client::{HttpClient, HttpClientOptions};
use eggmail_server::tls::acme::authority::{
    AuthorityAccount, AuthorityTiming, CertificateAuthority, CertificateOrder, ExternalAccount, IssuedCertificate,
};
use eggmail_server::tls::acme::error::{AcmeError, AcmeErrorKind};
use eggmail_server::tls::acme::failure_category::describe;
use eggmail_server::tls::acme::http_challenges::HttpChallenges;
use eggmail_server::tls::acme::proof::ProofOfControl;
use eggmail_server::tls::material::certificates_in;
use eggmail_testkit::http_response;
use eggmail_tls::Certificate;
use rustls::RootCertStore;
use zeroize::Zeroizing;

use crate::acme_rig::{AcmeRig, EMAIL, HOST, TIMING, ZONE, dns_proof, owned};
use crate::fake_cloudflare::{CREATE, DELETE, ZONES};
use crate::mock_authority::{CertificateMode, Verdict, problem, raw_answer, url_safe};
use crate::stores::{START, only};

const WILDCARD: &str = "*.service.example";

fn subjects(issued: &IssuedCertificate) -> Vec<String> {
    let certificates = certificates_in(&issued.chain_pem).expect("complete PEM text");
    certificates.iter().map(|one| Certificate::parse(one).expect("a certificate").subject()).collect()
}

fn external(key_id: &str, key: &[u8]) -> ExternalAccount {
    ExternalAccount { key_id: key_id.to_owned(), key: Zeroizing::new(url_safe(key)) }
}

async fn reissue(rig: &AcmeRig, account: &AuthorityAccount, names: &[&str]) -> Result<IssuedCertificate, AcmeError> {
    let records = rig.cloudflare.records();
    let order = CertificateOrder { names: &owned(names), proof: dns_proof(&records), replaced_chain: None };
    rig.client().issue(account, &order).await
}

#[tokio::test]
async fn an_order_ends_with_a_chain_for_its_names_and_no_records_left() {
    let rig = AcmeRig::start().await;
    let issued = rig.issue(&[ZONE, WILDCARD]).await.expect("a certificate");
    assert_eq!(subjects(&issued).len(), 2);
    let mut names = issued.leaf.dns_names().to_vec();
    names.sort();
    assert_eq!(names, [WILDCARD, ZONE]);
    let created: Vec<_> = rig.cloudflare.calls_of(CREATE).into_iter().map(|call| call.body).collect();
    assert_eq!(created.len(), 2);
    assert_eq!(created[0]["name"], created[1]["name"]);
    assert_ne!(created[0]["content"], created[1]["content"]);
    assert_eq!((rig.cloudflare.record_count(), rig.cloudflare.count(DELETE)), (0, 2));
    assert!(rig.authority.calls().iter().all(|call| call.status < 400), "{:?}", rig.authority.calls());
    assert!(rig.logged().is_empty(), "{:?}", rig.logged());
}

#[tokio::test]
async fn a_record_of_someone_else_at_the_challenge_name_stays() {
    let rig = AcmeRig::start().await;
    let other = rig.cloudflare.add_record(ZONE, &format!("_acme-challenge.{HOST}"), "left-by-another-tool");
    rig.issue(&[HOST]).await.expect("a certificate");
    assert_eq!(only(rig.cloudflare.records_in(ZONE)).id, other);
}

#[tokio::test]
async fn a_restored_account_orders_without_registering_again() {
    let rig = AcmeRig::start().await;
    let client = rig.client();
    let registered = client.register(Some(EMAIL), None).await.expect("an account");
    let restored = client.restore(registered.url.clone(), registered.key.clone()).await.expect("the same account");
    reissue(&rig, &restored, &[HOST]).await.expect("a certificate");
    assert_eq!((rig.authority.count("newAccount"), rig.authority.known_accounts()), (1, 1));
}

#[tokio::test]
async fn refusals_keep_the_words_of_the_authority_and_server_errors_are_temporary() {
    for (status, kind, is_temporary) in [
        (500, "serverInternal", true),
        (503, "serverInternal", true),
        (429, "rateLimited", true),
        (400, "malformed", false),
        (403, "unauthorized", false),
        (400, "rejectedIdentifier", false),
    ] {
        let rig = AcmeRig::start().await;
        rig.authority.fail("newOrder", status, kind, "scripted");
        let error = rig.refused(&[HOST]).await;
        assert_eq!(error.message, format!("ACME server error: scripted ({kind})"));
        assert_eq!(error.is_temporary(), is_temporary, "{status} {kind}");
        assert_eq!((rig.authority.count("newOrder"), rig.cloudflare.calls().len()), (1, 0), "{status} {kind}");
    }
}

#[tokio::test]
async fn a_rate_limit_carries_the_wait_the_authority_asks_for() {
    for (endpoint, retry_after, expected) in [
        ("newOrder", "18000", Some(18_000)),
        ("newAccount", "600", Some(600)),
        ("certificate", "120", Some(120)),
        ("newOrder", "soon", None),
        ("newOrder", "-5", None),
        ("newOrder", "", None),
        ("newOrder", "Wed, 21 Oct 2015 07:28:00 GMT", Some(0)),
    ] {
        let rig = AcmeRig::start().await;
        let refusal = problem(429, "rateLimited", "slow down");
        let refusal = refusal.replacen("\r\n", &format!("\r\nRetry-After: {retry_after}\r\n"), 1);
        rig.authority.answer(endpoint, 1, Some(refusal));
        let error = rig.refused(&[HOST]).await;
        assert_eq!(error.message, "ACME server error: slow down (rateLimited)");
        assert_eq!(error.retry_after, expected.map(Duration::from_secs), "{endpoint} {retry_after}");
        assert_eq!(rig.authority.count(endpoint), 1, "{endpoint} {retry_after}");
    }
}

#[tokio::test]
async fn a_rejected_name_stops_before_any_challenge() {
    let rig = AcmeRig::start().await;
    rig.authority.change(|rules| rules.rejected_names.push(HOST.to_owned()));
    let error = rig.refused(&[HOST]).await;
    assert!(error.message.contains(&format!("will not issue for \"{HOST}\"")), "{error}");
    assert_eq!((rig.cloudflare.calls().len(), rig.authority.count("challenge")), (0, 0));
}

#[tokio::test]
async fn a_refused_nonce_is_replaced_by_a_fresh_one() {
    let rig = AcmeRig::start().await;
    rig.authority.refuse_nonces(2);
    rig.issue(&[HOST]).await.expect("two refusals are absorbed");
    assert_eq!(rig.authority.count_with("newAccount", 400), 2);

    let rig = AcmeRig::start().await;
    rig.authority.answer("certificate", 2, Some(problem(400, "badNonce", "JWS has an invalid anti-replay nonce")));
    rig.issue(&[HOST]).await.expect("the download is repeated");
    assert_eq!((rig.authority.count("certificate"), rig.authority.count("newOrder")), (3, 1));
}

#[tokio::test]
async fn endless_nonce_refusals_end_as_a_temporary_failure() {
    let rig = AcmeRig::start().await;
    rig.authority.refuse_nonces(1000);
    let error = rig.refused(&[HOST]).await;
    assert!(error.message.contains("(badNonce)") && error.is_temporary(), "{error}");
    assert!((1..=16).contains(&rig.authority.count("newAccount")), "{}", rig.authority.count("newAccount"));
    assert_eq!((rig.authority.known_accounts(), rig.authority.count("newOrder")), (0, 0));

    let rig = AcmeRig::start().await;
    rig.authority.answer("certificate", 20, Some(problem(400, "badNonce", "JWS has an invalid anti-replay nonce")));
    let error = rig.refused(&[HOST]).await;
    assert!(error.is_temporary(), "{error}");
    assert_eq!((rig.authority.count("newOrder"), rig.authority.count("finalize")), (1, 1));
}

#[tokio::test]
async fn damaged_answers_are_named_failures() {
    const UNREADABLE: &str = "the CA's answer could not be understood";
    const REFUSED: &str = "the CA refused the request";
    let without_orders = "{\"newNonce\":\"http://ca.test/nonce\",\"newAccount\":\"http://ca.test/account\"}";
    let too_large = "x".repeat(2 * 1024 * 1024);
    for (endpoint, answer, category) in [
        ("directory", http_response(200, "{not json"), UNREADABLE),
        ("directory", http_response(200, "<html>please log in</html>"), UNREADABLE),
        ("directory", http_response(200, without_orders), UNREADABLE),
        ("newOrder", http_response(201, "{\"status\":\"pend"), UNREADABLE),
        ("newOrder", http_response(201, &too_large), UNREADABLE),
        ("newOrder", http_response(502, "<h1>502</h1>"), REFUSED),
    ] {
        let rig = AcmeRig::start().await;
        rig.authority.answer(endpoint, 1, Some(answer));
        let error = rig.refused(&[HOST]).await;
        assert!(error.is_temporary(), "{endpoint}: {error}");
        assert_eq!(describe(Some(&error.message)), category, "{endpoint}: {error}");
    }
}

#[tokio::test]
async fn an_authority_that_cannot_be_reached_is_a_temporary_failure() {
    const UNREACHED: &str = "the CA could not be reached";
    let rig = AcmeRig::start().await;
    rig.authority.answer("newOrder", 1, None);
    let timing = AuthorityTiming { request_timeout: Duration::from_millis(200), ..TIMING };
    let client = rig.client_with(timing);
    let account = client.register(None, None).await.expect("an account");
    let records = rig.cloudflare.records();
    let order = CertificateOrder { names: &owned(&[HOST]), proof: dns_proof(&records), replaced_chain: None };
    let error = client.issue(&account, &order).await.err().expect("no answer comes");
    assert_eq!(error.message, "The ACME server did not answer in time.");
    assert_eq!((error.is_temporary(), describe(Some(&error.message))), (true, UNREACHED));

    let http = HttpClient::start(RootCertStore::empty(), HttpClientOptions::default()).expect("the client starts");
    let closed = "http://127.0.0.1:1/directory".to_owned();
    let client = CertificateAuthority::new(http, closed, TIMING, rig.clock.clone(), rig.log.clone());
    let error = client.register(None, None).await.err().expect("nobody listens");
    assert_eq!((error.is_temporary(), describe(Some(&error.message))), (true, UNREACHED), "{error}");
}

#[tokio::test]
async fn a_failure_after_the_records_exist_still_removes_them() {
    for (endpoint, answer) in
        [("challenge", None), ("finalize", Some(problem(500, "serverInternal", "database is down")))]
    {
        let rig = AcmeRig::start().await;
        rig.authority.answer(endpoint, 1, answer);
        let error = rig.refused(&[HOST]).await;
        assert!(error.is_temporary(), "{endpoint}: {error}");
        assert_eq!((rig.cloudflare.count(CREATE), rig.cloudflare.record_count()), (1, 0), "{endpoint}");
    }
}

#[tokio::test]
async fn a_failed_proof_carries_the_explanation_of_the_authority() {
    let rig = AcmeRig::start().await;
    rig.authority.validate_with(|_| Verdict::Refused("dns", "NXDOMAIN looking up TXT".to_owned()));
    let error = rig.refused(&[HOST]).await;
    let expected = format!("Authorization for {HOST} ended as Invalid: NXDOMAIN looking up TXT (dns)");
    assert_eq!(error.message, expected);
    assert_eq!(describe(Some(&error.message)), "the CA could not validate the challenge");
    assert_eq!((rig.cloudflare.record_count(), rig.authority.count("finalize")), (0, 0));

    for (status, shown) in [("expired", "Expired"), ("deactivated", "Deactivated"), ("revoked", "Revoked")] {
        let rig = AcmeRig::start().await;
        rig.authority.validate_with(move |_| Verdict::EndsAs(status));
        let error = rig.refused(&[HOST]).await;
        assert!(error.message.contains(&format!("ended as {shown}")), "{error}");
        assert_eq!(rig.cloudflare.record_count(), 0, "{status}");
    }
}

#[tokio::test]
async fn a_proof_that_is_never_checked_is_given_up() {
    let rig = AcmeRig::start().await;
    rig.authority.validate_with(|_| Verdict::StillPending);
    let error = rig.refused(&[HOST]).await;
    assert_eq!(error.message, format!("Authorization for {HOST} is still Pending after 45 checks"));
    assert_eq!((rig.cloudflare.record_count(), rig.authority.count("finalize")), (0, 0));
}

#[tokio::test]
async fn slow_checks_and_slow_orders_are_waited_for() {
    let rig = AcmeRig::start().await;
    rig.authority.change(|rules| (rules.validation_polls, rules.processing_polls) = (6, 3));
    rig.issue(&[HOST]).await.expect("a certificate");

    rig.authority.change(|rules| rules.processing_retry_after = Some(1));
    let started = Instant::now();
    rig.issue(&[HOST]).await.expect("a certificate");
    assert!(started.elapsed() >= Duration::from_secs(3), "{:?}", started.elapsed());
}

#[tokio::test]
async fn records_get_time_to_spread_before_the_authority_looks() {
    const DELAY: Duration = Duration::from_millis(300);
    let rig = AcmeRig::start().await;
    let records = rig.cloudflare.records();
    let started = Instant::now();
    let proof = ProofOfControl::Dns { records: &records, propagation_delay: DELAY };
    rig.issue_proving(&[ZONE, WILDCARD], proof, None).await.expect("a certificate");
    assert!((DELAY..DELAY * 2).contains(&started.elapsed()), "{:?}", started.elapsed());
}

#[tokio::test]
async fn a_name_already_proven_is_not_proven_again() {
    let rig = AcmeRig::start().await;
    rig.authority.change(|rules| rules.reuses_authorizations = true);
    let account = rig.client().register(Some(EMAIL), None).await.expect("an account");
    reissue(&rig, &account, &[HOST]).await.expect("a certificate");
    reissue(&rig, &account, &[HOST]).await.expect("another certificate");
    assert_eq!((rig.cloudflare.count(CREATE), rig.authority.answered_challenges()), (1, 1));
}

#[tokio::test]
async fn when_the_second_record_is_refused_the_first_is_removed() {
    let rig = AcmeRig::start().await;
    rig.cloudflare.fail_after(CREATE, 1, 403, 10000, "Authentication error");
    let error = rig.refused(&[ZONE, WILDCARD]).await;
    assert!(error.message.contains("10000: Authentication error"), "{error}");
    assert_eq!((rig.cloudflare.record_count(), rig.authority.answered_challenges()), (0, 0));
}

#[tokio::test]
async fn a_record_that_cannot_be_removed_is_named_in_the_log_and_the_certificate_is_kept() {
    let rig = AcmeRig::start().await;
    rig.cloudflare.fail(DELETE, 1, 403, 10000, "Authentication error");
    rig.issue(&[HOST]).await.expect("a certificate");
    let leftover = only(rig.cloudflare.records_in(ZONE)).id;
    let line = only(rig.logged());
    assert!(line.starts_with("Warning acme: the DNS-01 answer '") && line.contains(&leftover), "{line}");
    assert!(line.contains("HTTP 403") && line.contains("remove it by hand"), "{line}");
}

#[tokio::test]
async fn a_dns_provider_that_is_down_is_a_temporary_failure() {
    let rig = AcmeRig::start().await;
    rig.cloudflare.answer(ZONES, 3, None);
    let error = rig.refused(&[HOST]).await;
    assert!(error.is_temporary() && error.message.starts_with("Cloudflare: "), "{error}");
    assert_eq!(rig.authority.answered_challenges(), 0);
}

#[tokio::test]
async fn an_order_that_stays_or_turns_bad_says_so() {
    let rig = AcmeRig::start().await;
    rig.authority.change(|rules| rules.processing_polls = u32::MAX);
    let error = rig.refused(&[HOST]).await;
    assert_eq!(error.message, "The order is still Processing after it was finalized after 45 checks");

    let rig = AcmeRig::start().await;
    rig.authority.change(|rules| {
        (rules.processing_polls, rules.finalize_ends_invalid) = (2, Some("CAA record prohibits issuance"));
    });
    let error = rig.refused(&[HOST]).await;
    let expected = "The CA marked the order invalid after it was finalized: CAA record prohibits issuance";
    assert!(error.message.starts_with(expected), "{error}");
    assert_eq!(rig.authority.count("certificate"), 0);

    for status in ["invalid", "expired"] {
        let rig = AcmeRig::start().await;
        rig.authority.change(|rules| rules.order_turns = Some(status));
        rig.refused(&[HOST]).await;
        assert_eq!((rig.authority.count("finalize"), rig.cloudflare.record_count()), (0, 0), "{status}");
    }
}

#[tokio::test]
async fn a_chain_is_kept_leaf_first() {
    let warning = "the CA's chain does not contain the issuer";
    for (mode, count, logged) in [
        (CertificateMode::Normal, 2, None),
        (CertificateMode::WrongOrder, 2, Some("unusual order")),
        (CertificateMode::LeafOnly, 1, Some(warning)),
    ] {
        let rig = AcmeRig::start().await;
        rig.authority.change(|rules| rules.certificate_mode = mode);
        let subjects = subjects(&rig.issue(&[HOST]).await.expect("a certificate"));
        assert!(subjects[0].contains(HOST) && subjects.len() == count, "{mode:?}: {subjects:?}");
        match logged {
            None => assert!(rig.logged().is_empty(), "{:?}", rig.logged()),
            Some(part) => assert!(only(rig.logged()).contains(part), "{mode:?}: {:?}", rig.logged()),
        }
    }
}

#[tokio::test]
async fn a_certificate_that_does_not_answer_the_order_is_refused() {
    for (mode, expected) in [
        (CertificateMode::WrongNames, "does not cover 'mx.service.example' (it covers other.service.example)."),
        (CertificateMode::WrongKey, "no certificate for the key of this order"),
        (CertificateMode::NoLeaf, "no certificate for the key of this order"),
        (CertificateMode::Truncated, "certificate chain is damaged or cut off"),
        (CertificateMode::Garbage, "The CA sent no certificate"),
        (CertificateMode::Empty, "The CA sent no certificate"),
        (CertificateMode::AlreadyExpired, "already expired"),
    ] {
        let rig = AcmeRig::start().await;
        rig.authority.change(|rules| rules.certificate_mode = mode);
        let error = rig.refused(&[HOST]).await;
        assert!(error.message.contains(expected), "{mode:?}: {error}");
        assert_eq!(describe(Some(&error.message)), "the CA sent a certificate that does not match the order");
        assert_eq!(rig.cloudflare.record_count(), 0);
    }
}

#[tokio::test]
async fn an_external_account_is_bound_and_checked() {
    let secret: Vec<u8> = (1..=16).collect();
    let rig = AcmeRig::start().await;
    rig.authority.change(|rules| {
        rules.needs_external_account = true;
        rules.external_keys.insert("kid-1".to_owned(), url_safe(&secret));
    });
    let client = rig.client();
    let not_text = ExternalAccount { key_id: "kid-1".to_owned(), key: Zeroizing::new("not base64!".to_owned()) };
    for (binding, expected) in [
        (None, "This CA requires external account binding: set Acme:EabKeyId"),
        (Some(external("kid-1", &[9; 16])), "MAC does not verify"),
        (Some(external("kid-9", &secret)), "'kid-9' of the external account binding is unknown"),
        (Some(not_text), "Acme:EabHmacKey"),
    ] {
        let error = client.register(Some(EMAIL), binding.as_ref()).await.err().expect("the account is refused");
        assert!(error.message.contains(expected), "{error}");
        assert_eq!(describe(Some(&error.message)), "the CA needs or refused external account binding");
    }

    assert_eq!(rig.authority.known_accounts(), 0);
    client.register(Some(EMAIL), Some(&external("kid-1", &secret))).await.expect("an account");
    assert_eq!(rig.authority.known_accounts(), 1);
}

#[tokio::test]
async fn a_lost_account_differs_from_a_deactivated_one() {
    let rig = AcmeRig::start().await;
    let account = rig.client().register(Some(EMAIL), None).await.expect("an account");
    rig.authority.deactivate_accounts();
    let error = reissue(&rig, &account, &[HOST]).await.err().expect("the account is refused");
    assert_eq!(error.message, "ACME server error: The account has been deactivated (unauthorized)");
    assert_eq!(error.kind, AcmeErrorKind::Lasting);

    rig.authority.forget_accounts();
    let error = reissue(&rig, &account, &[HOST]).await.err().expect("the account is refused");
    assert_eq!(error.kind, AcmeErrorKind::AccountUnknown);
    assert_eq!(rig.authority.count("newAccount"), 1);
}

#[tokio::test]
async fn the_suggested_window_is_read_whatever_its_time_zone() {
    let rig = AcmeRig::start().await;
    let issued = rig.issue(&[HOST]).await.expect("a certificate");
    let client = rig.client();
    assert!(client.renewal_suggestion(&issued.chain_pem).await.expect("no suggestion").is_none());
    assert_eq!(rig.authority.count("renewalInfo"), 0);

    let window = "{\"start\":\"2026-10-20T12:00:00+02:00\",\"end\":\"2026-10-20T08:30:00-03:00\"}";
    let body = format!("{{\"suggestedWindow\":{window},\"explanationURL\":\"https://ca.example/why\"}}");
    rig.authority.change(|rules| {
        rules.offers_renewal_info = true;
        rules.renewal_info = Some(raw_answer(200, &[("Retry-After", "7200")], &body));
    });
    let suggestion = client.renewal_suggestion(&issued.chain_pem).await.expect("an answer").expect("a suggestion");
    let window = &suggestion.info.suggested_window;
    let start = time::macros::datetime!(2026-10-20 10:00 UTC);
    assert_eq!((window.start, window.end), (start, start + Duration::from_mins(90)));
    assert_eq!(suggestion.ask_again_after, Some(Duration::from_hours(2)));
    assert_eq!(suggestion.info.explanation_url.as_deref(), Some("https://ca.example/why"));

    let paths = rig.authority.calls().into_iter().filter(|call| call.endpoint == "renewalInfo").map(|call| call.path);
    let path = only(paths.collect());
    let identifier = path.strip_prefix("/renewal-info/").expect("the identifier follows the address");
    let is_url_safe_byte = |byte: u8| byte.is_ascii_alphanumeric() || b"-_".contains(&byte);
    let is_url_safe = |part: &str| !part.is_empty() && part.bytes().all(is_url_safe_byte);
    assert!(identifier.split('.').all(is_url_safe) && identifier.split('.').count() == 2, "{identifier}");
}

#[tokio::test]
async fn a_failed_question_about_renewal_keeps_its_kind_and_wait() {
    let rig = AcmeRig::start().await;
    rig.authority.change(|rules| rules.offers_renewal_info = true);
    let issued = rig.issue(&[HOST]).await.expect("a certificate");
    let too_large = "x".repeat(2 * 1024 * 1024);
    for (answer, is_temporary, retry_after) in [
        (raw_answer(429, &[("Retry-After", "1800")], "{}"), true, Some(1800)),
        (problem(503, "serverInternal", "maintenance"), true, None),
        (problem(404, "malformed", "no such certificate"), false, None),
        (http_response(200, "{\"suggestedWindow\":"), true, None),
        (http_response(200, &too_large), true, None),
    ] {
        rig.authority.answer("renewalInfo", 1, Some(answer));
        let error = rig.client().renewal_suggestion(&issued.chain_pem).await.err().expect("the question fails");
        assert_eq!(error.is_temporary(), is_temporary, "{error}");
        assert_eq!(error.retry_after, retry_after.map(Duration::from_secs), "{error}");
    }
}

#[tokio::test]
async fn an_order_names_the_certificate_it_replaces_and_goes_on_without_a_refused_link() {
    for (status, kind, goes_on) in [
        (409, "alreadyReplaced", true),
        (400, "malformed", true),
        (409, "conflict", true),
        (403, "unauthorized", true),
        (500, "serverInternal", true),
        (503, "serverInternal", true),
        (404, "malformed", true),
        (429, "rateLimited", false),
    ] {
        let rig = AcmeRig::start().await;
        rig.authority.change(|rules| rules.offers_renewal_info = true);
        let old = rig.issue(&[HOST]).await.expect("a certificate");
        let records = rig.cloudflare.records();
        rig.authority.fail("newOrder", status, kind, "scripted");
        let renewed = rig.issue_proving(&[HOST], dns_proof(&records), Some(&old.chain_pem)).await;
        assert_eq!(renewed.is_ok(), goes_on, "{status} {kind}");
        let expected = if goes_on { 3 } else { 2 };
        assert_eq!(rig.authority.count("newOrder"), expected, "{status} {kind}");
        let is_logged = rig.logged().iter().any(|line| line.contains("refused the replaces link"));
        assert_eq!(is_logged, goes_on, "{status} {kind}");

        rig.issue_proving(&[HOST], dns_proof(&records), Some(&old.chain_pem)).await.expect("a certificate");
        let last = rig.authority.placed_orders().pop().expect("an order");
        assert!(last.replaces.is_some_and(|identifier| identifier.contains('.')), "{status} {kind}");
    }
}

on_sqlite_store! {
    async fn an_http_order_publishes_its_answer_and_removes_it(store) {
        let rig = AcmeRig::sharing(store.clock.clone(), store.log.clone()).await;
        let config = store.config.clone();
        let challenges = HttpChallenges::new(config.clone(), store.clock.clone(), store.log.clone());
        let (seen, asked) = std::sync::mpsc::channel();
        rig.authority.validate_with(move |proof| {
            let renewals = tokio::runtime::Handle::current();
            let renewals = tokio::task::block_in_place(|| renewals.block_on(config.acme_renewals()));
            let state = renewals.expect("the store answers").into_iter().find_map(|one| one.challenge_state_json);
            let is_published = state.is_some_and(|state| state.contains(&proof.key_authorization));
            seen.send((proof.kind, proof.token.clone())).expect("the test listens");
            if is_published { Verdict::Valid } else { Verdict::Refused("unauthorized", "404".to_owned()) }
        });
        let proof = ProofOfControl::Http { challenges: &challenges, certificate_name: "default" };
        rig.issue_proving(&[HOST], proof, None).await.expect("a certificate");
        let (kind, token) = asked.recv().expect("the proof is checked");
        assert_eq!(kind, "http-01");
        assert_eq!(challenges.find(&token).await, None);
        assert_eq!(rig.cloudflare.calls().len(), 0);
    }

    async fn a_failed_http_proof_names_the_port_the_authority_uses(store) {
        let rig = AcmeRig::sharing(store.clock.clone(), store.log.clone()).await;
        rig.authority.validate_with(|_| Verdict::Refused("connection", "Timeout during connect".to_owned()));
        let challenges = HttpChallenges::new(store.config.clone(), store.clock.clone(), store.log.clone());
        let proof = ProofOfControl::Http { challenges: &challenges, certificate_name: "default" };
        let error = rig.issue_proving(&[HOST], proof, None).await.err().expect("the proof fails");
        for part in ["Timeout during connect", "port 80", "Acme:Http01ListenPort"] {
            assert!(error.message.contains(part), "{error}");
        }

        let error = rig.issue_proving(&[WILDCARD], proof, None).await.err().expect("a wildcard needs DNS-01");
        assert!(error.message.contains(WILDCARD) && error.message.contains("only DNS-01"), "{error}");
        assert_eq!(store.now(), START);
    }
}
