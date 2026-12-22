use std::sync::Arc;
use std::time::Duration;

use eggmail_auth::spf::{SpfEvaluator, SpfOptions, SpfRequest, SpfStatus};
use eggmail_core::BoxFuture;
use eggmail_core::futures::join_all;
use eggmail_dns::{RecordType, ResponseCode};
use eggmail_testkit::ManualClock;
use time::OffsetDateTime;

use crate::spf::support::{HELO, check, evaluator, evaluator_with, ip, request, usual_request};
use crate::troubled_dns::{AlwaysAnswers, SilentDns, UnreachableDns, UnreachableFor};
use crate::zone::zone;

#[tokio::test]
async fn results_carry_the_lookup_counts() {
    let lines = [
        "example.com TXT v=spf1 a:v1.example.org include:i.example.org -all",
        "i.example.org TXT v=spf1 -all",
    ];
    let result = check(&lines, SpfOptions::default()).await;
    assert_eq!(result.status, SpfStatus::Fail);
    assert_eq!(result.status.name(), "fail");
    assert_eq!((result.lookup_count, result.void_lookup_count), (2, 1));
    assert_eq!(result.domain, "example.com");
}

#[tokio::test]
async fn explanations_can_name_the_receiving_host_and_the_time() {
    let dns = zone(&[
        "example.com TXT v=spf1 -all exp=why.example.org",
        "why.example.org TXT %{r} at %{t} for %{h}",
    ]);
    let now = OffsetDateTime::from_unix_timestamp(1_700_000_000).expect("a valid time");
    let options = SpfOptions { receiving_host: "mx.test".to_owned(), ..SpfOptions::default() };
    let evaluator = SpfEvaluator::new(dns, Arc::new(ManualClock::starting_at(now)), options);
    let result = evaluator.check(&usual_request()).await;
    assert_eq!(result.explanation.as_deref(), Some("mx.test at 1700000000 for helo.example.net"));
}

#[tokio::test]
async fn the_default_explanation_can_be_left_out() {
    let options = SpfOptions { default_explanation: None, ..SpfOptions::default() };
    let result = check(&["example.com TXT v=spf1 -all"], options).await;
    assert_eq!((result.status, result.explanation), (SpfStatus::Fail, None));
}

#[tokio::test]
async fn explanations_can_be_turned_off() {
    let options = SpfOptions { evaluates_explanations: false, ..SpfOptions::default() };
    let lines = ["example.com TXT v=spf1 -all exp=why.example.org", "why.example.org TXT nope"];
    assert_eq!(check(&lines, options).await.explanation, None);
}

#[tokio::test]
async fn lower_lookup_limits_are_enforced() {
    let lines = [
        "example.com TXT v=spf1 a:h1.example.org a:h2.example.org a:h3.example.org -all",
        "h1.example.org A 198.51.100.1",
        "h2.example.org A 198.51.100.2",
        "h3.example.org A 198.51.100.3",
    ];
    let options = SpfOptions { max_lookups: 2, ..SpfOptions::default() };
    assert_eq!(check(&lines, options).await.status, SpfStatus::PermError);
}

#[tokio::test]
async fn a_null_sender_is_checked_as_postmaster_of_the_helo_name() {
    let lines = [
        "helo.example.net TXT v=spf1 exists:%{l}.%{o}.example.org -all",
        "postmaster.helo.example.net.example.org A 127.0.0.2",
    ];
    for mail_from in [None, Some("")] {
        let session =
            evaluator(&lines, SpfOptions::default()).check_session(ip("192.0.2.3"), HELO, mail_from).await;
        assert_eq!(session.mail_from, None);
        assert_eq!(session.helo.status, SpfStatus::Pass);
        assert_eq!(session.effective(), &session.helo);
        assert_eq!(session.effective().domain, HELO);
    }
}

#[tokio::test]
async fn a_session_checks_helo_and_mail_from_separately() {
    let lines = ["helo.example.net TXT v=spf1 -all", "example.com TXT v=spf1 ip4:192.0.2.3 -all"];
    let session = evaluator(&lines, SpfOptions::default())
        .check_session(ip("192.0.2.3"), HELO, Some("bounce@example.com"))
        .await;
    assert_eq!(session.helo.status, SpfStatus::Fail);
    assert_eq!(session.effective().status, SpfStatus::Pass);
    assert_eq!(session.effective().domain, "example.com");
    assert_eq!(session.mail_from.as_ref(), Some(session.effective()));
}

#[tokio::test]
async fn the_helo_check_can_be_skipped_only_when_there_is_a_mail_from() {
    let lines = ["helo.example.net TXT v=spf1 -all", "example.com TXT v=spf1 +all"];
    let evaluator = evaluator(&lines, SpfOptions { always_checks_helo: false, ..SpfOptions::default() });
    let skipped = evaluator.check_session(ip("192.0.2.3"), HELO, Some("u@example.com")).await;
    assert_eq!(skipped.helo.status, SpfStatus::None);
    assert_eq!(skipped.effective().status, SpfStatus::Pass);

    let null_sender = evaluator.check_session(ip("192.0.2.3"), HELO, None).await;
    assert_eq!(null_sender.helo.status, SpfStatus::Fail);
}

#[test]
fn a_mail_from_without_a_local_part_is_checked_as_postmaster() {
    let request = SpfRequest::for_mail_from(ip("192.0.2.3"), HELO, "example.com");
    assert_eq!((request.domain.as_str(), request.sender.as_str()), ("example.com", "postmaster@example.com"));
}

#[tokio::test]
async fn an_unreachable_resolver_is_a_temporary_error() {
    let result = evaluator_with(UnreachableDns, SpfOptions::default()).check(&usual_request()).await;
    assert_eq!(result.status, SpfStatus::TempError);
    assert!(result.reason.is_some());
}

#[tokio::test]
async fn an_unreachable_resolver_deep_in_the_evaluation_is_a_temporary_error() {
    let working = zone(&["example.com TXT v=spf1 a:mail.example.org -all"]);
    let dns = UnreachableFor { record_type: RecordType::A, working };
    let result = evaluator_with(dns, SpfOptions::default()).check(&usual_request()).await;
    assert_eq!(result.status, SpfStatus::TempError);
}

#[tokio::test]
async fn an_error_response_is_a_temporary_error() {
    let dns = AlwaysAnswers(ResponseCode::FORMAT_ERROR);
    let result = evaluator_with(dns, SpfOptions::default()).check(&usual_request()).await;
    assert_eq!(result.status, SpfStatus::TempError);
}

#[tokio::test]
async fn a_silent_resolver_runs_into_the_overall_timeout() {
    let options = SpfOptions { timeout: Duration::from_millis(50), ..SpfOptions::default() };
    let result = evaluator_with(SilentDns, options).check(&usual_request()).await;
    assert_eq!(result.status, SpfStatus::TempError);
    assert_eq!(result.reason.as_deref(), Some("evaluation timed out"));
}

#[tokio::test]
async fn concurrent_checks_do_not_share_their_lookup_counts() {
    let lines = [
        "example.com TXT v=spf1 a:h1.example.org a:h2.example.org a:h3.example.org a:h4.example.org a:h5.example.org -all",
        "h1.example.org A 198.51.100.1",
        "h2.example.org A 198.51.100.2",
        "h3.example.org A 198.51.100.3",
        "h4.example.org A 198.51.100.4",
        "h5.example.org A 192.0.2.3",
    ];
    let evaluator = evaluator(&lines, SpfOptions::default());
    let requests = vec![usual_request(); 200];
    let checks = requests.iter().map(|request| Box::pin(evaluator.check(request)) as BoxFuture<'_, _>);
    for result in join_all(checks).await {
        assert_eq!((result.status, result.lookup_count), (SpfStatus::Pass, 5));
    }
}

#[tokio::test]
async fn a_deep_chain_of_includes_stops_at_the_nesting_limit() {
    let chain: Vec<String> =
        (0..50).map(|i| format!("n{i}.example.org TXT v=spf1 include:n{}.example.org -all", i + 1)).collect();
    let mut lines: Vec<&str> = chain.iter().map(String::as_str).collect();
    lines.push("example.com TXT v=spf1 include:n0.example.org -all");
    let result = check(&lines, SpfOptions { max_lookups: 1000, ..SpfOptions::default() }).await;
    assert_eq!(result.status, SpfStatus::PermError);
    assert!(result.reason.is_some_and(|reason| reason.contains("nesting")));
}

#[tokio::test]
async fn a_hostile_macro_expansion_is_bounded() {
    let record = format!("example.com TXT v=spf1 exists:{}.example.org -all", "%{s}".repeat(900));
    let sender = format!("{}@example.com", "x".repeat(200));
    let result = evaluator(&[&record], SpfOptions::default())
        .check(&request("192.0.2.3", "example.com", &sender))
        .await;
    assert_eq!(result.status, SpfStatus::PermError);
}
