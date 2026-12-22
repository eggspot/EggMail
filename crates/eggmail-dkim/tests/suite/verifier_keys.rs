use std::sync::Arc;

use eggmail_core::BoxFuture;
use eggmail_dkim::{DkimFailure, DkimResult, DkimStatus, SignerOptions, VerifierOptions};
use eggmail_dns::{DnsError, DnsFailure, DnsResolver, DnsResponse, RecordType, ResponseCode};
use eggmail_testkit::StaticDns;

use crate::messages::{
    KEY_NAME, dns, dns_with_record, key, key_record, message, options, sign_with, signed_message, signer_with,
    verifier_with, verify, verify_one,
};

struct UnreachableDns;

impl DnsResolver for UnreachableDns {
    fn query<'a>(&'a self, _: &'a str, _: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        Box::pin(async { Err(DnsError::new(DnsFailure::Timeout, "no answer")) })
    }
}

async fn verify_with_dns(dns: Arc<dyn DnsResolver>) -> DkimResult {
    verify_one(&verifier_with(dns, VerifierOptions::default()), signed_message()).await
}

async fn verify_with_record(record: &str) -> DkimResult {
    verify_with_dns(dns_with_record(record)).await
}

#[track_caller]
fn assert_rejected(result: &DkimResult, status: DkimStatus, failure: DkimFailure) {
    assert_eq!((result.status, result.failure), (status, Some(failure)), "{}", result.reason);
}

#[tokio::test]
async fn a_dns_failure_is_temporary() {
    for code in [ResponseCode::SERVER_FAILURE, ResponseCode::REFUSED] {
        let dns = dns();
        dns.fail_with(KEY_NAME, RecordType::TXT, code);
        assert_rejected(&verify_with_dns(dns).await, DkimStatus::TempError, DkimFailure::KeyDnsError);
    }

    let result = verify_with_dns(Arc::new(UnreachableDns)).await;
    assert_rejected(&result, DkimStatus::TempError, DkimFailure::KeyDnsError);
}

#[tokio::test]
async fn a_missing_key_is_permanent() {
    let without_text = StaticDns::default();
    without_text.address(KEY_NAME, "192.0.2.1");

    for dns in [StaticDns::default(), without_text] {
        let result = verify_with_dns(Arc::new(dns)).await;
        assert_rejected(&result, DkimStatus::PermError, DkimFailure::KeyNotFound);
    }
}

#[tokio::test]
async fn another_selector_has_no_key_and_is_named_in_the_result() {
    let signed = sign_with(&signer_with(SignerOptions::new("example.com", "other"), key()), &message());
    let result = verify(signed).await;

    assert_rejected(&result, DkimStatus::PermError, DkimFailure::KeyNotFound);
    assert_eq!(result.selector.as_deref(), Some("other"));
    assert_eq!(result.domain.as_deref(), Some("example.com"));
}

#[tokio::test]
async fn a_key_behind_an_alias_is_found() {
    let dns = StaticDns::default();
    dns.cname(KEY_NAME, "keys.provider.example").txt("keys.provider.example", &key_record(key()));

    assert!(verify_with_dns(Arc::new(dns)).await.is_pass());
}

#[tokio::test]
async fn the_key_is_found_among_other_text_records() {
    let dns = StaticDns::default();
    dns.txt(KEY_NAME, "google-site-verification=abc").txt(KEY_NAME, &key_record(key()));

    assert!(verify_with_dns(Arc::new(dns)).await.is_pass());
}

#[tokio::test]
async fn a_revoked_key_fails() {
    let result = verify_with_record("v=DKIM1; k=rsa; p=").await;

    assert_rejected(&result, DkimStatus::Fail, DkimFailure::KeyRevoked);
}

#[tokio::test]
async fn a_malformed_key_record_is_a_permanent_error() {
    let records = [
        "v=DKIM1; k=rsa; p=!!!notbase64!!!".to_owned(),
        "v=DKIM1; k=rsa; p=AAAA".to_owned(),
        "v=DKIM1; k=rsa".to_owned(),
        "v=DKIM2; k=rsa; p=AAAA".to_owned(),
        "this is not a key record".to_owned(),
        "v=DKIM1; k=rsa; p=AAAA; p=BBBB".to_owned(),
        format!("v=DKIM1; k=rsa; p={}", "A".repeat(4000)),
        format!("v=DKIM1; k=rsa; p={}", "A".repeat(20_000)),
    ];

    for record in records {
        let result = verify_with_record(&record).await;
        assert_rejected(&result, DkimStatus::PermError, DkimFailure::MalformedKeyRecord);
    }
}

#[tokio::test]
async fn a_key_of_another_type_does_not_match() {
    let record = "v=DKIM1; k=ed25519; p=11qYAYKxCrfVS/7TyWQHOg7hcvPapiMlrwIaaPcHURo=";

    assert_rejected(&verify_with_record(record).await, DkimStatus::PermError, DkimFailure::KeyTypeMismatch);
}

#[tokio::test]
async fn restrictions_in_the_key_record_are_honoured() {
    for restriction in ["h=sha1", "s=other"] {
        let result = verify_with_record(&format!("{}; {restriction}", key_record(key()))).await;
        assert_rejected(&result, DkimStatus::PermError, DkimFailure::KeyDoesNotPermit);
    }

    for restriction in
        ["h=sha256", "h=sha1:sha256", "s=email", "s=*", "s=other:email", "n=some notes; unknowntag=ignored"]
    {
        let result = verify_with_record(&format!("{}; {restriction}", key_record(key()))).await;
        assert!(result.is_pass(), "{restriction}: {}", result.reason);
    }
}

#[tokio::test]
async fn a_key_under_test_is_pointed_out_and_the_result_stays_real() {
    let verifier =
        verifier_with(dns_with_record(&format!("{}; t=y", key_record(key()))), VerifierOptions::default());
    let passed = verify_one(&verifier, signed_message()).await;
    let failed = verify_one(&verifier, signed_message().replace("the body", "evil")).await;

    assert!(passed.is_pass() && passed.has_testing_key);
    assert!(failed.status == DkimStatus::Fail && failed.has_testing_key);
}

#[tokio::test]
async fn a_strict_key_requires_the_identity_in_the_signing_domain_itself() {
    let signed_as = |identity: &str| {
        let options = SignerOptions { identity: Some(identity.to_owned()), ..options() };
        sign_with(&signer_with(options, key()), &message())
    };
    let strict =
        verifier_with(dns_with_record(&format!("{}; t=s", key_record(key()))), VerifierOptions::default());

    let subdomain = verify_one(&strict, signed_as("@sub.example.com")).await;
    assert_rejected(&subdomain, DkimStatus::Fail, DkimFailure::InvalidIdentity);
    assert!(verify_one(&strict, signed_as("@example.com")).await.is_pass());
    assert!(verify_one(&strict, signed_message()).await.is_pass());

    let lax = verify(signed_as("@sub.example.com")).await;
    assert!(lax.is_pass());
    assert_eq!(lax.identity.as_deref(), Some("@sub.example.com"));
}

#[tokio::test]
async fn key_size_limits_are_configurable() {
    let small_limit = VerifierOptions { max_key_bits: 1024, ..VerifierOptions::default() };
    let result = verify_one(&verifier_with(dns(), small_limit), signed_message()).await;
    assert_rejected(&result, DkimStatus::PermError, DkimFailure::KeyTooLarge);

    let cautious = VerifierOptions { weak_key_below_bits: 4096, ..VerifierOptions::default() };
    let result = verify_one(&verifier_with(dns(), cautious), signed_message()).await;
    assert!(result.is_pass() && result.has_weak_key);
}

#[tokio::test]
async fn a_512_bit_key_is_never_accepted() {
    let record = "v=DKIM1; k=rsa; p=MFwwDQYJKoZIhvcNAQEBBQADSwAwSAJBAOG+MxQHdOWclCmNtNFhD2+2whqBEKg+\
        HC3WwodUPbPieGozVDsxqWmu5/4vdqGAOiuGUiAIDTeMvgxwZwFDzCcCAwEAAQ==";
    let result = verify_with_record(record).await;

    assert!(
        matches!(result.failure, Some(DkimFailure::KeyTooSmall | DkimFailure::MalformedKeyRecord)),
        "{}",
        result.reason
    );
}
