use std::sync::Arc;
use std::time::Duration;

use eggmail_dkim::{Canonicalization, DkimError, DkimSigner, SignerOptions};

use crate::messages::{
    NOW, clock, key, message, options, other_key, sign_with, signature_field, signer, signer_with, signing_only,
    verifier, verify_one,
};
use crate::reference::tags;

fn tag(field: &str, name: &str) -> String {
    tags(field).remove(name).unwrap_or_default()
}

fn count_of(field: &str, header: &str) -> usize {
    tag(field, "h").split(':').filter(|name| name.eq_ignore_ascii_case(header)).count()
}

fn error_of(options: SignerOptions) -> Option<DkimError> {
    DkimSigner::new(options, key().clone(), clock()).err()
}

#[test]
fn the_signature_field_has_the_expected_shape() {
    let field = signature_field(&signer(), &message());
    let expected = "DKIM-Signature: v=1; a=rsa-sha256; c=relaxed/relaxed; d=example.com; s=sel;";
    let lines: Vec<&str> = field.trim_end_matches("\r\n").split("\r\n").collect();
    let tags = tags(&field);

    assert!(field.starts_with(expected), "{field}");
    assert!(field.ends_with("\r\n") && !field.contains("\r\n\r\n"));
    assert_eq!(tags["t"], NOW.unix_timestamp().to_string());
    assert_eq!(tags["bh"].len(), 44);
    assert_eq!(tags["b"].len(), 344);
    assert!(["l", "x", "i"].iter().all(|name| !tags.contains_key(*name)));
    assert!(lines.iter().all(|line| line.len() <= 78), "{field}");
    assert!(lines[1..].iter().all(|line| line.starts_with('\t')), "{field}");
}

#[test]
fn signing_twice_at_the_same_time_gives_the_same_signature() {
    assert_eq!(signature_field(&signer(), &message()), signature_field(&signer(), &message()));
}

#[test]
fn listed_headers_are_oversigned_by_default() {
    let field = signature_field(&signer(), &message());

    for (header, count) in
        [("From", 2), ("Subject", 2), ("Content-Type", 2), ("Cc", 1), ("List-Unsubscribe", 1), ("Received", 0)]
    {
        assert_eq!(count_of(&field, header), count, "{header}");
    }
}

#[test]
fn oversigning_can_be_turned_off() {
    let signer = signer_with(SignerOptions { oversigns: false, ..options() }, key());
    let field = signature_field(&signer, &message());

    assert_eq!(count_of(&field, "From"), 1);
    assert_eq!(count_of(&field, "Cc"), 0);
}

#[test]
fn the_header_list_starts_with_from_and_names_each_instance() {
    let repeated = format!("Comments: first\r\nComments: second\r\n{}", message());
    let plain = message();
    let cases: [(&[&str], &str, &str); 3] = [
        (&["From", "Comments"], &repeated, "From:Comments:Comments"),
        (&["Subject"], &plain, "From:Subject"),
        (&["subject", "Subject", "SUBJECT"], &plain, "From:subject"),
    ];

    for (names, message, expected) in cases {
        let signer = signer_with(signing_only(names), key());
        assert_eq!(tag(&signature_field(&signer, message), "h"), expected);
    }
}

#[test]
fn the_canonicalization_is_configurable() {
    for header in [Canonicalization::Relaxed, Canonicalization::Simple] {
        for body in [Canonicalization::Relaxed, Canonicalization::Simple] {
            let options =
                SignerOptions { header_canonicalization: header, body_canonicalization: body, ..options() };
            let field = signature_field(&signer_with(options, key()), &message());
            assert_eq!(tag(&field, "c"), format!("{header}/{body}"));
        }
    }
}

#[test]
fn lifetime_and_identity_are_written_when_set() {
    let options = SignerOptions {
        lifetime: Some(Duration::from_secs(3600)),
        identity: Some("a;b=c@mail.example.com".to_owned()),
        ..options()
    };
    let field = signature_field(&signer_with(options, key()), &message());

    assert_eq!(tag(&field, "x"), (NOW.unix_timestamp() + 3600).to_string());
    assert_eq!(tag(&field, "i"), "a=3Bb=3Dc@mail.example.com");
}

#[test]
fn the_timestamp_can_be_left_out() {
    let options = SignerOptions { includes_timestamp: false, ..options() };

    assert!(!tags(&signature_field(&signer_with(options, key()), &message())).contains_key("t"));
}

#[test]
fn the_domain_is_written_in_lower_case_without_a_final_dot() {
    let signer = signer_with(SignerOptions::new("Example.COM.", "sel"), key());

    assert_eq!(signer.domain(), "example.com");
    assert_eq!(signer.selector(), "sel");
    assert_eq!(tag(&signature_field(&signer, &message()), "d"), "example.com");
}

#[test]
fn messages_a_verifier_would_not_accept_are_not_signed() {
    let crowded = format!("From: a@example.com\r\n{}\r\nbody\r\n", "X-H: v\r\n".repeat(1100));
    let comments = |count| "Comments: x\r\n".repeat(count) + &message();
    let signs_comments = signer_with(
        SignerOptions { signed_headers: vec!["Comments".to_owned()], ..options() },
        key(),
    );

    assert_eq!(signer().sign(b"Subject: x\r\n\r\nbody\r\n"), Err(DkimError::MissingFrom));
    assert_eq!(signer().sign(crowded.as_bytes()), Err(DkimError::TooManyHeaders));
    assert_eq!(signs_comments.sign(comments(600).as_bytes()), Err(DkimError::TooManySignedHeaders));
    assert!(signs_comments.sign(comments(200).as_bytes()).is_ok());
}

#[tokio::test]
async fn a_message_without_a_body_can_be_signed() {
    let message = "From: a@example.com\r\nSubject: x\r\n";

    assert!(verify_one(&verifier(), sign_with(&signer(), message)).await.is_pass());
}

#[test]
fn invalid_options_are_rejected_with_the_reason() {
    let with_identity =
        |identity: &str| SignerOptions { identity: Some(identity.to_owned()), ..options() };
    let cases = [
        (SignerOptions::new("not a domain", "s"), DkimError::InvalidDomain),
        (SignerOptions::new("localhost", "s"), DkimError::InvalidDomain),
        (SignerOptions::new("example.com", "bad;sel"), DkimError::InvalidSelector),
        (SignerOptions::new("example.com", ""), DkimError::InvalidSelector),
        (with_identity("a@other.org"), DkimError::InvalidIdentity),
        (with_identity("a@notexample.com"), DkimError::InvalidIdentity),
        (SignerOptions { lifetime: Some(Duration::ZERO), ..options() }, DkimError::InvalidLifetime),
        (signing_only(&["Bad:Name"]), DkimError::InvalidHeaderName("Bad:Name".to_owned())),
        (signing_only(&["Bad Name"]), DkimError::InvalidHeaderName("Bad Name".to_owned())),
    ];

    for (options, error) in cases {
        assert_eq!(error_of(options), Some(error));
    }

    assert_eq!(error_of(with_identity("@sub.mail.example.com")), None);
}

#[test]
fn signatures_for_several_domains_are_independent() {
    let first = signer();
    let second = signer_with(SignerOptions::new("example.org", "b"), other_key());
    let signed = sign_with(&second, &sign_with(&first, &message()));

    assert_eq!(signed.matches("DKIM-Signature:").count(), 2);
    assert!(signed.contains(&signature_field(&first, &message())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_signer_serves_many_tasks() {
    let signer = Arc::new(signer());
    let verifier = Arc::new(verifier());
    let tasks: Vec<_> = (0..64)
        .map(|number| {
            let (signer, verifier) = (Arc::clone(&signer), Arc::clone(&verifier));
            tokio::spawn(async move {
                let message = crate::messages::message_with_body(&format!("Body number {number}\r\n"));
                verify_one(&verifier, sign_with(&signer, &message)).await.is_pass()
            })
        })
        .collect();

    for task in tasks {
        assert!(task.await.expect("a finished task"));
    }
}
