use std::sync::Arc;
use std::time::Duration;

use eggmail_core::https::{HttpsError, HttpsMethod};
use eggmail_testkit::{ScriptedHttps, https_response};
use eggmail_tls::mta_sts::{MAX_POLICY_BYTES, MtaStsFetchError, MtaStsFetchFailure, MtaStsMode};
use eggmail_tls::{MtaStsFetcher, MtaStsPolicy, TlsFailure};

const POLICY: &str = "version: STSv1\r\nmode: enforce\r\nmx: mail.example.com\r\nmax_age: 86400\r\n";

async fn fetch(https: &Arc<ScriptedHttps>, domain: &str) -> Result<MtaStsPolicy, MtaStsFetchError> {
    MtaStsFetcher::new(Arc::clone(https) as _).fetch(domain).await
}

async fn failure_of(status: u16, content_type: &str, body: &[u8]) -> MtaStsFetchError {
    let response = https_response(status, content_type, body);
    let https = ScriptedHttps::answering(move |_| Ok(response.clone()));
    let error = fetch(&https, "example.com").await.expect_err("a failure");
    assert_eq!(https.request_count(), 1);
    error
}

#[tokio::test]
async fn the_policy_comes_from_the_well_known_address() {
    let https = ScriptedHttps::answering(|_| Ok(https_response(200, "text/plain", POLICY)));

    let policy = fetch(&https, "Example.COM.").await.expect("a policy");
    fetch(&https, "münchen.example").await.expect("a policy");

    assert_eq!(policy.mode, MtaStsMode::Enforce);
    let requests = https.requests();
    assert_eq!(requests[0].method, HttpsMethod::Get);
    assert_eq!(requests[0].url, "https://mta-sts.example.com/.well-known/mta-sts.txt");
    assert_eq!(requests[0].header("User-Agent"), Some("EggMail-MTA-STS/1.0"));
    assert_eq!(requests[1].url, "https://mta-sts.xn--mnchen-3ya.example/.well-known/mta-sts.txt");
}

#[tokio::test]
async fn plain_text_in_utf8_is_accepted_however_it_is_written() {
    for content_type in [
        "text/plain",
        "TEXT/PLAIN; charset=UTF-8",
        "text/plain; charset=us-ascii",
        "text/plain; charset=\"utf-8\"",
    ] {
        let https = ScriptedHttps::answering(move |_| Ok(https_response(200, content_type, POLICY)));

        assert!(fetch(&https, "example.com").await.is_ok(), "{content_type}");
    }
}

#[tokio::test]
async fn other_content_types_are_refused() {
    for content_type in
        ["", "text/html", "application/json", "application/octet-stream", "text/plain; charset=iso-8859-2"]
    {
        let error = failure_of(200, content_type, POLICY.as_bytes()).await;

        assert_eq!(error.failure, MtaStsFetchFailure::ContentType, "{content_type}");
        assert_eq!(error.tls_failure(), TlsFailure::StsPolicyFetchError);
    }
}

#[tokio::test]
async fn redirects_and_other_statuses_than_200_are_refused() {
    for status in [301, 302, 307, 308] {
        assert_eq!(failure_of(status, "text/plain", b"").await.failure, MtaStsFetchFailure::Redirected);
    }

    for status in [201, 204, 403, 404, 500] {
        let error = failure_of(status, "text/plain", POLICY.as_bytes()).await;

        assert_eq!(error.failure, MtaStsFetchFailure::HttpStatus);
        assert_eq!(error.tls_failure(), TlsFailure::StsPolicyFetchError);
    }
}

#[tokio::test]
async fn a_body_over_the_limit_is_refused_and_one_at_the_limit_is_read() {
    let filled = |length: usize| format!("{POLICY}{}", "x".repeat(length - POLICY.len()));

    let too_large = failure_of(200, "text/plain", filled(MAX_POLICY_BYTES + 1).as_bytes()).await;
    let at_the_limit = failure_of(200, "text/plain", filled(MAX_POLICY_BYTES).as_bytes()).await;

    assert_eq!(too_large.failure, MtaStsFetchFailure::TooLarge);
    assert_eq!(at_the_limit.failure, MtaStsFetchFailure::InvalidPolicy);
}

#[tokio::test]
async fn an_invalid_policy_is_reported_without_quoting_it() {
    for body in [b"hello world".as_slice(), &[0x76, 0x65, 0xFF, 0xFE]] {
        let error = failure_of(200, "text/plain", body).await;

        assert_eq!(error.failure, MtaStsFetchFailure::InvalidPolicy);
        assert_eq!(error.tls_failure(), TlsFailure::StsPolicyInvalid);
        assert!(!error.detail.contains("hello"));
    }
}

#[tokio::test(start_paused = true)]
async fn a_server_that_does_not_answer_times_out() {
    let https = ScriptedHttps::answering(|_| Ok(https_response(200, "text/plain", POLICY)));
    https.never_answer();
    let fetcher = MtaStsFetcher::new(https).with_timeout(Duration::from_secs(3));

    let error = fetcher.fetch("example.com").await.expect_err("a timeout");

    assert_eq!(error.failure, MtaStsFetchFailure::Timeout);
}

#[tokio::test]
async fn connection_and_certificate_problems_are_told_apart() {
    for (problem, failure, tls_failure) in [
        (HttpsError::InvalidCertificate, MtaStsFetchFailure::InvalidCertificate, TlsFailure::StsWebpkiInvalid),
        (HttpsError::Connection, MtaStsFetchFailure::Connection, TlsFailure::StsPolicyFetchError),
        (HttpsError::NonPublicAddress, MtaStsFetchFailure::Connection, TlsFailure::StsPolicyFetchError),
    ] {
        let https = ScriptedHttps::answering(move |_| Err(problem));

        let error = fetch(&https, "example.com").await.expect_err("a failure");

        assert_eq!((error.failure, error.tls_failure()), (failure, tls_failure));
    }
}

#[tokio::test]
async fn an_invalid_domain_never_reaches_the_network() {
    let https = ScriptedHttps::answering(|_| Ok(https_response(200, "text/plain", POLICY)));
    for domain in [
        "",
        "exa mple.com",
        "example.com/../evil",
        "example.com:8443",
        "user@example.com",
        "192.0.2.1",
        "-bad.example.com",
    ] {
        let error = fetch(&https, domain).await.expect_err(domain);

        assert_eq!(error.failure, MtaStsFetchFailure::InvalidDomain);
    }

    assert_eq!(https.request_count(), 0);
}
