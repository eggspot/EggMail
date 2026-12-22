use eggmail_dkim::authentication_results::{format, format_all};
use eggmail_dkim::{DkimResult, DkimStatus, SignerOptions};

use crate::messages::{key, message, options, sign_with, signed_message, signer_with, verify};

#[tokio::test]
async fn a_pass_names_the_key_size_and_the_signature() {
    let options = SignerOptions { identity: Some("@mail.example.com".to_owned()), ..options() };
    let result = verify(sign_with(&signer_with(options, key()), &message())).await;
    let prefix = result.signature_prefix.clone().expect("a signature prefix");

    assert_eq!(
        format(&result),
        format!(
            "dkim=pass (2048-bit key) header.d=example.com header.i=@mail.example.com header.s=sel header.b={prefix}"
        )
    );
}

#[tokio::test]
async fn a_failure_carries_a_quoted_reason() {
    let text = format(&verify(signed_message().replace("the body", "evil")).await);
    let expected = "dkim=fail reason=\"body hash did not verify\" header.d=example.com header.s=sel header.b=";

    assert!(text.starts_with(expected), "{text}");
}

#[test]
fn result_names_follow_rfc_8601() {
    let names = [
        (DkimStatus::Pass, "pass"),
        (DkimStatus::Fail, "fail"),
        (DkimStatus::Neutral, "neutral"),
        (DkimStatus::TempError, "temperror"),
        (DkimStatus::PermError, "permerror"),
        (DkimStatus::None, "none"),
    ];

    for (status, name) in names {
        assert_eq!(status.name(), name);
    }
}

#[test]
fn an_unsigned_message_has_neither_properties_nor_a_reason() {
    let result = DkimResult { reason: "message is not signed".into(), ..DkimResult::default() };

    assert_eq!(format(&result), "dkim=none");
    assert_eq!(format_all(&[]), ["dkim=none"]);
}

#[test]
fn reasons_are_made_safe_and_identities_quoted_when_needed() {
    let result = DkimResult {
        status: DkimStatus::Fail,
        reason: "bad \"quote\" \\ and\r\nnewline é".into(),
        domain: Some("example.com".to_owned()),
        identity: Some("we ird@example.com".to_owned()),
        ..DkimResult::default()
    };

    assert_eq!(
        format(&result),
        "dkim=fail reason=\"bad \\\"quote\\\" \\\\ and  newline  \" header.d=example.com \
         header.i=\"we ird@example.com\""
    );
}

#[test]
fn each_signature_gives_its_own_result() {
    let passed = DkimResult {
        status: DkimStatus::Pass,
        domain: Some("a.example".to_owned()),
        selector: Some("s1".to_owned()),
        signature_prefix: Some("AAAAAAAA".to_owned()),
        ..DkimResult::default()
    };
    let failed = DkimResult {
        status: DkimStatus::PermError,
        reason: "no key".into(),
        domain: Some("b.example".to_owned()),
        selector: Some("s2".to_owned()),
        ..DkimResult::default()
    };

    assert_eq!(
        format_all(&[passed, failed]),
        [
            "dkim=pass header.d=a.example header.s=s1 header.b=AAAAAAAA",
            "dkim=permerror reason=\"no key\" header.d=b.example header.s=s2",
        ]
    );
}
