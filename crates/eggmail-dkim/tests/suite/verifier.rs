use std::sync::Arc;
use std::time::Duration;

use eggmail_dkim::{Canonicalization, DkimFailure, DkimStatus, SignerOptions, VerifierOptions};
use eggmail_testkit::ManualClock;

use crate::messages::{
    NOW, clock, dns, insert_before_blank_line, key, message, message_with_body, options, other_key, replaced,
    sign_with, signed_message, signer_with, signing_only, verifier_at, verify, verify_one,
};
use crate::reference::{Template, tags};

const CANONICALIZATIONS: [Canonicalization; 2] = [Canonicalization::Relaxed, Canonicalization::Simple];

async fn failure_of(message: impl AsRef<[u8]>) -> Option<DkimFailure> {
    verify(message).await.failure
}

#[tokio::test]
async fn own_signatures_verify_in_every_canonicalization() {
    let bodies = [
        "Hello,\r\n\r\nThis is the body.\r\n",
        "",
        "\r\n",
        "no final newline",
        "trailing blank lines\r\n\r\n\r\n",
        "  leading and trailing  \t \r\n\t\r\n",
        "beyond ASCII: éè\r\n",
    ];

    for header in CANONICALIZATIONS {
        for body in CANONICALIZATIONS {
            let options =
                SignerOptions { header_canonicalization: header, body_canonicalization: body, ..options() };
            let signer = signer_with(options, key());
            for text in bodies {
                let result = verify(sign_with(&signer, &message_with_body(text))).await;
                assert!(result.is_pass(), "{header}/{body} {text:?}: {}", result.reason);
            }
        }
    }
}

#[tokio::test]
async fn a_pass_describes_the_signature() {
    let signed = signed_message();
    let result = verify(&signed).await;
    let prefix = result.signature_prefix.as_deref().expect("a signature prefix");

    assert!(result.is_pass());
    assert_eq!(result.failure, None);
    assert_eq!(result.domain.as_deref(), Some("example.com"));
    assert_eq!(result.selector.as_deref(), Some("sel"));
    assert_eq!(result.algorithm.as_deref(), Some("rsa-sha256"));
    assert_eq!(result.key_bits, Some(2048));
    assert!(!result.has_weak_key && !result.has_testing_key);
    assert!(!result.has_body_length_limit && !result.is_body_partially_signed);
    assert_eq!(result.header_canonicalization, Some(Canonicalization::Relaxed));
    assert_eq!(result.body_canonicalization, Some(Canonicalization::Relaxed));
    assert_eq!(result.signed_at, Some(NOW));
    assert_eq!(result.expires_at, None);
    assert_eq!(prefix, &tags(&signed)["b"][..8]);
}

#[tokio::test]
async fn an_unsigned_message_has_no_result_to_speak_of() {
    let result = verify(message()).await;

    assert_eq!(result.status, DkimStatus::None);
    assert_eq!(result.failure, Some(DkimFailure::NoSignature));
}

#[tokio::test]
async fn empty_and_broken_messages_still_give_a_result() {
    for text in ["", "\r\n", "garbage", "\0\0\0", ":::\r\n\r\n", "DKIM-Signature:\r\n\r\n", "DKIM-Signature"] {
        assert!(!verify(text).await.is_pass(), "{text:?}");
    }
}

#[tokio::test]
async fn the_name_of_the_signature_field_may_be_written_differently() {
    let signed = replaced(&signed_message(), "DKIM-Signature:", "dkim-signature :");

    assert!(verify(signed).await.is_pass());
}

#[tokio::test]
async fn a_changed_body_is_reported_as_such() {
    let signed = signed_message();

    assert_eq!(failure_of(replaced(&signed, "the body", "the bodz")).await, Some(DkimFailure::BodyHashMismatch));
    assert_eq!(failure_of(signed + "extra line\r\n").await, Some(DkimFailure::BodyHashMismatch));
}

#[tokio::test]
async fn a_changed_or_removed_signed_header_breaks_the_signature() {
    let changes = [
        ("Subject: Test message", "Subject: Test messagf"),
        ("To: Bob <bob@example.net>", "To: Mallory <bob@example.net>"),
        ("From: Alice <alice@example.com>", "From: Alice <alice@example.org>"),
        ("Message-ID: <1234@example.com>", "Message-ID: <9999@example.com>"),
        ("Subject: Test message\r\n", ""),
    ];

    for (find, replacement) in changes {
        let result = verify(replaced(&signed_message(), find, replacement)).await;
        assert_eq!(result.status, DkimStatus::Fail, "{replacement}");
        assert_eq!(result.failure, Some(DkimFailure::SignatureMismatch), "{replacement}");
    }
}

#[tokio::test]
async fn changes_outside_the_signature_do_not_matter() {
    let signed = signed_message();

    assert!(verify(replaced(&signed, "by mx.example.com", "by other.example.com")).await.is_pass());
    assert!(verify(format!("Received: from relay\r\n{signed}")).await.is_pass());
    assert!(verify(format!("X-Spam-Score: 0\r\n{signed}")).await.is_pass());
}

#[tokio::test]
async fn oversigning_catches_headers_added_after_signing() {
    let added = [
        "From: mallory@evil.example\r\n",
        "Subject: injected\r\n",
        "Date: Tue, 13 Oct 2026 12:00:00 +0000\r\n",
        "Content-Type: text/html\r\n",
        "Cc: victim@example.net\r\n",
        "Reply-To: mallory@evil.example\r\n",
        "List-Unsubscribe: <https://evil.example/u>\r\n",
    ];

    for header in added {
        let signed = signed_message();
        let on_top = failure_of(format!("{header}{signed}")).await;
        let at_the_end = failure_of(insert_before_blank_line(&signed, header)).await;
        assert_eq!(on_top, Some(DkimFailure::SignatureMismatch), "{header}");
        assert_eq!(at_the_end, Some(DkimFailure::SignatureMismatch), "{header}");
    }
}

#[tokio::test]
async fn without_oversigning_an_added_header_goes_unnoticed() {
    let signer = signer_with(SignerOptions { oversigns: false, ..options() }, key());
    let signed = sign_with(&signer, &message());

    for header in ["Subject: injected\r\n", "Cc: victim@example.net\r\n"] {
        assert!(verify(format!("{header}{signed}")).await.is_pass(), "{header}");
    }
}

#[tokio::test]
async fn an_unsigned_from_header_is_pointed_out() {
    let signer = signer_with(SignerOptions { oversigns: false, ..options() }, key());
    let signed = sign_with(&signer, &message());
    let intact = verify(&signed).await;
    let injected = verify(format!("From: evil@example.org\r\n{signed}")).await;

    assert!(intact.is_pass() && intact.are_all_from_headers_signed);
    assert!(injected.is_pass() && !injected.are_all_from_headers_signed);
    assert!(verify(signed_message()).await.are_all_from_headers_signed);
}

#[tokio::test]
async fn a_changed_signature_or_body_hash_value_fails() {
    let signed = signed_message();
    for (tag, failure) in [("b", DkimFailure::SignatureMismatch), ("bh", DkimFailure::BodyHashMismatch)] {
        let value_start = signed.find(&format!("{tag}=")).expect("the tag") + tag.len() + 1;
        let position = value_start + signed[value_start..].find(|c: char| c.is_ascii_alphanumeric()).expect("a value");
        let flipped = if signed[position..].starts_with('A') { "B" } else { "A" };
        let tampered = format!("{}{flipped}{}", &signed[..position], &signed[position + 1..]);
        assert_eq!(failure_of(tampered).await, Some(failure), "{tag}");
    }
}

#[tokio::test]
async fn a_signature_made_with_another_key_does_not_verify() {
    let signed = sign_with(&signer_with(options(), other_key()), &message());

    assert_eq!(failure_of(signed).await, Some(DkimFailure::SignatureMismatch));
}

#[tokio::test]
async fn folding_the_signature_value_differently_does_not_matter() {
    let options = SignerOptions {
        header_canonicalization: Canonicalization::Simple,
        body_canonicalization: Canonicalization::Simple,
        ..options()
    };
    let signed = sign_with(&signer_with(options, key()), &message());
    let value_start = signed.find(" b=").or_else(|| signed.find("\tb=")).expect("a b= tag") + 3;
    let rest = &signed[value_start..];
    let rewrapped = format!("{}{}\r\n\t {}", &signed[..value_start], &rest[..2], &rest[2..]);

    assert!(verify(rewrapped).await.is_pass());
}

#[tokio::test]
async fn an_expired_signature_fails_after_the_allowed_clock_skew() {
    let options = SignerOptions { lifetime: Some(Duration::from_secs(3600)), ..options() };
    let signed = sign_with(&signer_with(options, key()), &message());
    let clock = clock();
    let verifier = verifier_at(dns(), clock.clone(), VerifierOptions::default());
    let strict = VerifierOptions { clock_skew: Duration::ZERO, ..VerifierOptions::default() };
    let strict_verifier = verifier_at(dns(), clock.clone(), strict);
    assert!(verify_one(&verifier, &signed).await.is_pass());

    clock.advance(Duration::from_secs(64 * 60));
    let within = verify_one(&verifier, &signed).await;
    assert!(within.is_pass());
    assert_eq!(within.expires_at, Some(NOW + Duration::from_secs(3600)));
    assert_eq!(verify_one(&strict_verifier, &signed).await.failure, Some(DkimFailure::Expired));

    clock.advance(Duration::from_secs(2 * 60));
    let expired = verify_one(&verifier, &signed).await;
    assert_eq!(expired.status, DkimStatus::Fail);
    assert_eq!(expired.failure, Some(DkimFailure::Expired));
}

#[tokio::test]
async fn an_expiry_beyond_the_calendar_never_comes() {
    let signed = Template::signing("from:to").with_tags("x=999999999999999; ").sign(&message(), key());
    let result = verify(signed).await;

    assert!(result.is_pass());
    assert_eq!(result.expires_at, None);
}

#[tokio::test]
async fn a_clock_before_1970_does_not_expire_signatures() {
    let signed = Template::signing("from:to").with_tags("x=10; ").sign(&message(), key());
    let clock = Arc::new(ManualClock::starting_at(time::macros::datetime!(1969-01-01 0:00 UTC)));
    let verifier = verifier_at(dns(), clock, VerifierOptions::default());

    assert!(verify_one(&verifier, signed).await.is_pass());
}

#[tokio::test]
async fn text_after_a_signed_length_is_pointed_out() {
    let signed = Template::signing("from:to:subject").covering(7).sign(&message_with_body("Hello\r\n"), key());
    let intact = verify(&signed).await;
    let appended = verify(format!("{signed}EVIL CONTENT\r\n")).await;

    assert!(intact.is_pass() && intact.has_body_length_limit && !intact.is_body_partially_signed);
    assert!(appended.is_pass() && appended.has_body_length_limit && appended.is_body_partially_signed);
}

#[tokio::test]
async fn a_signed_length_covers_exactly_that_text() {
    let signed = Template::signing("from:to:subject").covering(7).sign(&message_with_body("Hello\r\n"), key());

    for body in ["Hi\r\n", "Jello\r\nand more\r\n"] {
        let result = verify(replaced(&signed, "Hello\r\n", body)).await;
        assert_eq!(result.status, DkimStatus::Fail);
        assert_eq!(result.failure, Some(DkimFailure::BodyHashMismatch), "{body:?}");
    }
}

#[tokio::test]
async fn signed_lengths_can_be_refused() {
    let signed = Template::signing("from:to:subject").covering(7).sign(&message_with_body("Hello\r\n"), key());
    let options = VerifierOptions { rejects_body_length_limit: true, ..VerifierOptions::default() };
    let result = verify_one(&verifier_at(dns(), clock(), options), signed).await;

    assert_eq!(result.status, DkimStatus::Fail);
    assert_eq!(result.failure, Some(DkimFailure::BodyLengthRejected));
}

#[tokio::test]
async fn repeated_headers_are_covered_from_the_bottom_up() {
    let message = format!("Subject: top\r\n{}", message());
    let signed = Template::signing("from:subject").sign(&message, key());

    assert!(verify(&signed).await.is_pass());
    assert!(verify(replaced(&signed, "Subject: top", "Subject: changed")).await.is_pass());
    assert_eq!(
        failure_of(replaced(&signed, "Subject: Test message", "Subject: changed")).await,
        Some(DkimFailure::SignatureMismatch)
    );
}

#[tokio::test]
async fn listing_a_name_twice_covers_two_instances_in_order() {
    let comments = "Comments: first\r\nComments: second\r\n";
    let message = format!("{comments}{}", message());
    let signed = Template::signing("from:comments:comments").sign(&message, key());
    let swapped = replaced(&signed, comments, "Comments: second\r\nComments: first\r\n");
    let third_on_top = replaced(&signed, comments, &format!("Comments: third\r\n{comments}"));

    assert!(verify(&signed).await.is_pass());
    assert_eq!(failure_of(swapped).await, Some(DkimFailure::SignatureMismatch));
    assert!(verify(third_on_top).await.is_pass());
}

#[tokio::test]
async fn naming_a_header_once_more_than_it_exists_forbids_another() {
    let signed = Template::signing("from:from:subject").sign(&message(), key());

    assert!(verify(&signed).await.is_pass());
    assert!(!verify(format!("From: evil@example.org\r\n{signed}")).await.is_pass());
}

#[tokio::test]
async fn a_signature_may_cover_an_earlier_one_but_not_itself() {
    let dns = dns();
    dns.txt("b._domainkey.example.org", &crate::messages::key_record(other_key()));
    let verifier = verifier_at(dns, clock(), VerifierOptions::default());
    let outer_options = SignerOptions {
        domain: "example.org".to_owned(),
        selector: "b".to_owned(),
        oversigns: true,
        ..signing_only(&["From", "DKIM-Signature"])
    };
    let twice = sign_with(&signer_with(outer_options, other_key()), &signed_message());
    let broken = replaced(&twice, "s=sel;", "s=sel; zz=1;");

    let results = verifier.verify(twice.as_bytes()).await;
    assert_eq!(results.iter().map(|result| result.is_pass()).collect::<Vec<_>>(), [true, true]);
    let results = verifier.verify(broken.as_bytes()).await;
    assert_eq!(results.iter().map(|result| result.is_pass()).collect::<Vec<_>>(), [false, false]);
}

#[tokio::test]
async fn several_signatures_are_judged_separately_in_message_order() {
    let second = signer_with(SignerOptions::new("example.org", "b"), other_key());
    let twice = sign_with(&second, &signed_message());
    let dns = dns();
    dns.txt("b._domainkey.example.org", &crate::messages::key_record(other_key()));
    let results = verifier_at(dns, clock(), VerifierOptions::default()).verify(twice.as_bytes()).await;
    let wrong_key = crate::messages::dns();
    wrong_key.txt("b._domainkey.example.org", &crate::messages::key_record(key()));
    let mixed = verifier_at(wrong_key, clock(), VerifierOptions::default()).verify(twice.as_bytes()).await;

    assert!(results.iter().all(|result| result.is_pass()));
    assert_eq!(results[0].domain.as_deref(), Some("example.org"));
    assert_eq!(results[1].domain.as_deref(), Some("example.com"));
    assert_eq!(mixed[0].status, DkimStatus::Fail);
    assert!(mixed[1].is_pass());
}

#[tokio::test]
async fn a_large_message_verifies() {
    let body: String = (0..100_000).map(|line| format!("A line of body text number {line}  \r\n")).collect();

    assert!(verify(sign_with(&crate::messages::signer(), &message_with_body(&body))).await.is_pass());
}
