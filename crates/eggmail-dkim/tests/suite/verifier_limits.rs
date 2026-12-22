use std::sync::Arc;
use std::time::Duration;

use eggmail_dkim::{DkimFailure, DkimStatus, VerifierOptions};
use eggmail_dns::RecordType;
use eggmail_testkit::StaticDns;

use crate::messages::{
    KEY_NAME, dns, key, message, replaced, sign_with, signed_message, signer, verifier_with, verify, verify_one,
};
use crate::reference::Template;

const HANG_LIMIT: Duration = Duration::from_secs(60);

async fn failure_of(message: impl AsRef<[u8]>) -> Option<DkimFailure> {
    let result = verify(message).await;
    assert_ne!(result.status, DkimStatus::Pass);
    result.failure
}

fn without_tag(signed: &str, tag: &str) -> String {
    let position = signed
        .match_indices(&format!("{tag}="))
        .map(|(position, _)| position)
        .find(|position| signed[..*position].ends_with([' ', '\t']))
        .expect("the tag");
    format!("{}zz{}", &signed[..position], &signed[position..])
}

#[tokio::test]
async fn rsa_sha1_is_refused() {
    let result = verify(replaced(&signed_message(), "a=rsa-sha256", "a=rsa-sha1")).await;

    assert_eq!(result.status, DkimStatus::Fail);
    assert_eq!(result.failure, Some(DkimFailure::WeakAlgorithm));
    assert_eq!(result.algorithm.as_deref(), Some("rsa-sha1"));
    assert!(result.reason.contains("rsa-sha1"));
}

#[tokio::test]
async fn unknown_algorithms_and_versions_are_neutral() {
    let cases = [
        ("a=rsa-sha256", "a=ed25519-sha256", DkimFailure::UnsupportedAlgorithm),
        ("a=rsa-sha256", "a=rsa-sha512", DkimFailure::UnsupportedAlgorithm),
        ("a=rsa-sha256", "a=md5", DkimFailure::UnsupportedAlgorithm),
        ("v=1;", "v=2;", DkimFailure::UnsupportedVersion),
    ];

    for (find, replacement, failure) in cases {
        let result = verify(replaced(&signed_message(), find, replacement)).await;
        assert_eq!((result.status, result.failure), (DkimStatus::Neutral, Some(failure)), "{replacement}");
    }
}

#[tokio::test]
async fn a_signature_without_a_required_tag_is_neutral() {
    for tag in ["v", "a", "b", "bh", "d", "h", "s"] {
        let result = verify(without_tag(&signed_message(), tag)).await;
        assert_eq!(result.status, DkimStatus::Neutral, "{tag}");
        assert_eq!(result.failure, Some(DkimFailure::MalformedSignature), "{tag}");
        assert_eq!(result.reason, format!("missing {tag}= tag"));
    }
}

#[tokio::test]
async fn malformed_tag_values_are_neutral() {
    let cases = [
        ("d=example.com", "d=exa mple.com"),
        ("d=example.com", "d=-."),
        ("d=example.com", "d=localhost"),
        ("s=sel", "s=se;l"),
        ("s=sel", "s="),
        ("bh=", "bh=!!!"),
        ("c=relaxed/relaxed", "c=relaxed/sloppy"),
        ("t=", "t=x"),
    ];

    for (find, replacement) in cases {
        let result = verify(replaced(&signed_message(), find, replacement)).await;
        assert_eq!(result.status, DkimStatus::Neutral, "{replacement}");
        assert_eq!(result.failure, Some(DkimFailure::MalformedSignature), "{replacement}");
    }
}

#[tokio::test]
async fn a_signature_that_leaves_out_from_is_ignored() {
    let signed = Template::signing("to:subject").sign(&message(), key());

    assert_eq!(failure_of(signed).await, Some(DkimFailure::FromNotSigned));
}

#[tokio::test]
async fn an_identity_outside_the_signing_domain_is_neutral() {
    for identity in ["@other.org", "x@notexample.com", "example.com", "@example.com.evil.org"] {
        let tags = format!("i={identity}; ");
        let result = verify(Template::signing("from:to").with_tags(&tags).sign(&message(), key())).await;
        assert_eq!(result.status, DkimStatus::Neutral, "{identity}");
        assert_eq!(result.failure, Some(DkimFailure::InvalidIdentity), "{identity}");
    }
}

#[tokio::test]
async fn only_dns_is_asked_for_keys() {
    let other = Template::signing("from:to").with_tags("q=other/method; ").sign(&message(), key());
    let dns = Template::signing("from:to").with_tags("q=dns/txt; ").sign(&message(), key());

    assert_eq!(failure_of(other).await, Some(DkimFailure::UnsupportedQueryMethod));
    assert!(verify(dns).await.is_pass());
}

#[tokio::test]
async fn unknown_tags_are_ignored_and_repeated_tags_are_not() {
    let unknown = Template::signing("from:to").with_tags("zz=whatever; z=From:x|To:y; ").sign(&message(), key());
    let repeated = Template::signing("from:to").with_tags("t=1; t=2; ").sign(&message(), key());

    assert!(verify(unknown).await.is_pass());
    assert_eq!(failure_of(repeated).await, Some(DkimFailure::MalformedSignature));
}

#[tokio::test]
async fn too_many_header_fields_are_reported_and_not_processed() {
    let filler: String = (0..1500).map(|number| format!("X-Filler: {number}\r\n")).collect();
    let result = verify(crate::messages::insert_before_blank_line(&signed_message(), &filler)).await;

    assert_eq!(result.status, DkimStatus::Neutral);
    assert_eq!(result.failure, Some(DkimFailure::TooManyHeaders));
}

#[tokio::test]
async fn an_oversized_signature_is_neutral() {
    let signed = signed_message();
    let long_value = replaced(&signed, "v=1;", &format!("zz={}; v=1;", "x".repeat(20_000)));
    let extra_tags: String = (0..50).map(|number| format!("t{number}=1; ")).collect();
    let many_tags = replaced(&signed, "v=1;", &format!("{extra_tags}v=1;"));
    let many_names = replaced(&signed, "h=From", &format!("h={}From", "X-A:".repeat(700)));
    let options = VerifierOptions { max_signature_header_length: 1 << 20, ..VerifierOptions::default() };
    let patient_verifier = verifier_with(dns(), options);

    assert_eq!(failure_of(long_value).await, Some(DkimFailure::MalformedSignature));
    assert_eq!(failure_of(many_tags).await, Some(DkimFailure::MalformedSignature));
    assert_eq!(verify_one(&patient_verifier, many_names).await.failure, Some(DkimFailure::MalformedSignature));
}

#[tokio::test]
async fn only_the_configured_number_of_signatures_is_verified_with_one_lookup_per_key() {
    let combined = (0..7).fold(message(), |message, _| sign_with(&signer(), &message));
    let dns = dns();
    let results = verifier_with(dns.clone(), VerifierOptions::default()).verify(combined.as_bytes()).await;
    let skipped = results.iter().filter(|result| result.failure == Some(DkimFailure::SignatureLimitExceeded));

    assert_eq!(results.len(), 7);
    assert_eq!(results.iter().filter(|result| result.is_pass()).count(), 5);
    assert_eq!(skipped.filter(|result| result.status == DkimStatus::Neutral).count(), 2);
    assert_eq!(dns.query_count_of(KEY_NAME, RecordType::TXT), 1);

    let options = VerifierOptions { max_verified_signatures: 7, ..VerifierOptions::default() };
    let results = verifier_with(dns, options).verify(combined.as_bytes()).await;
    assert!(results.iter().all(|result| result.is_pass()));
}

#[tokio::test]
async fn a_hostile_message_causes_few_lookups() {
    let names = vec!["x-a"; 400].join(":");
    let signatures: String = (0..1000)
        .map(|number| {
            format!("DKIM-Signature: v=1; a=rsa-sha256; d=d{number}.example; s=s; h=from:{names}; bh=AAAA; b=AAAA\r\n")
        })
        .collect();
    let valid_looking = signatures.replace("bh=AAAA", &format!("bh={}=", "A".repeat(43)));
    let options = VerifierOptions { max_header_count: 2000, ..VerifierOptions::default() };

    for headers in [signatures, valid_looking] {
        let dns = Arc::new(StaticDns::default());
        let verifier = verifier_with(dns.clone(), options.clone());
        let hostile = headers + &message();
        let results = tokio::time::timeout(HANG_LIMIT, verifier.verify(hostile.as_bytes()))
            .await
            .expect("a quick answer");
        assert_eq!(results.len(), 1000);
        assert!(results.iter().all(|result| !result.is_pass()));
        assert!(dns.query_count() <= 5, "{} lookups", dns.query_count());
    }
}
