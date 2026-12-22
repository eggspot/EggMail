use eggmail_auth::dmarc::AlignmentMode::{self, Relaxed, Strict};
use eggmail_auth::dmarc::{AlignmentResult, DmarcInput, DmarcPolicy, DmarcStatus, is_aligned};
use eggmail_auth::spf::SpfStatus::{self, Fail, Neutral, Pass, PermError, SoftFail, TempError};

use crate::dmarc::support::{dkim, evaluate, input, input_with_dkim, input_with_spf};

const RELAXED_REJECT: &str = "_dmarc.example.com TXT v=DMARC1; p=reject";

struct Row {
    spf: (SpfStatus, &'static str),
    dkim: (&'static str, bool),
    modes: (AlignmentMode, AlignmentMode),
    aligned: (bool, bool),
}

const fn row(
    spf: (SpfStatus, &'static str),
    dkim: (&'static str, bool),
    modes: (AlignmentMode, AlignmentMode),
    aligned: (bool, bool),
) -> Row {
    Row { spf, dkim, modes, aligned }
}

const BOTH_RELAXED: (AlignmentMode, AlignmentMode) = (Relaxed, Relaxed);
const BOTH_STRICT: (AlignmentMode, AlignmentMode) = (Strict, Strict);
const STRICT_DKIM: (AlignmentMode, AlignmentMode) = (Relaxed, Strict);

const MATRIX: [Row; 22] = [
    row((Pass, "mail.example.com"), ("example.com", true), BOTH_RELAXED, (true, true)),
    row((Pass, "mail.example.com"), ("example.com", true), BOTH_STRICT, (false, true)),
    row((Pass, "mail.example.com"), ("mail.example.com", true), BOTH_STRICT, (false, false)),
    row((Pass, "example.com"), ("example.com", false), BOTH_RELAXED, (true, false)),
    row((Pass, "mail.example.com"), ("x.example.com", false), BOTH_STRICT, (false, false)),
    row((Pass, "bounce.example.com"), ("x.example.com", false), BOTH_STRICT, (false, false)),
    row((Pass, "bounce.example.com"), ("x.example.com", false), BOTH_RELAXED, (true, false)),
    row((Pass, "other.net"), ("x.other.net", false), BOTH_RELAXED, (false, false)),
    row((Pass, "other.net"), ("example.com", true), STRICT_DKIM, (false, true)),
    row((Pass, "other.net"), ("mail.example.com", true), STRICT_DKIM, (false, false)),
    row((Pass, "other.net"), ("x.mail.example.com", true), BOTH_RELAXED, (false, true)),
    row((Pass, "other.net"), ("x.mail.example.com", true), STRICT_DKIM, (false, false)),
    row((Pass, "other.net"), ("example.com", true), BOTH_RELAXED, (false, true)),
    row((Fail, "mail.example.com"), ("mail.example.com", false), BOTH_RELAXED, (false, false)),
    row((SoftFail, "mail.example.com"), ("mail.example.com", false), BOTH_RELAXED, (false, false)),
    row((Neutral, "mail.example.com"), ("mail.example.com", false), BOTH_RELAXED, (false, false)),
    row((SpfStatus::None, "mail.example.com"), ("mail.example.com", false), BOTH_RELAXED, (false, false)),
    row((TempError, "mail.example.com"), ("mail.example.com", false), BOTH_RELAXED, (false, false)),
    row((PermError, "mail.example.com"), ("mail.example.com", false), BOTH_RELAXED, (false, false)),
    row((Pass, "MAIL.EXAMPLE.COM."), ("Example.Com", true), BOTH_RELAXED, (true, true)),
    row((Pass, "evilexample.com"), ("evilexample.com", true), BOTH_RELAXED, (false, false)),
    row((Pass, "example.com.evil.net"), ("example.com.evil.net", true), BOTH_RELAXED, (false, false)),
];

#[tokio::test]
async fn a_message_passes_when_spf_or_dkim_passes_for_an_aligned_domain() {
    for (number, Row { spf, dkim: (domain, has_passed), modes, aligned }) in MATRIX.into_iter().enumerate() {
        let record = format!(
            "_dmarc.example.com TXT v=DMARC1; p=reject; aspf={}; adkim={}",
            modes.0.tag(),
            modes.1.tag()
        );
        let message = DmarcInput { dkim: vec![dkim(domain, has_passed)], ..input_with_spf("example.com", spf.0, spf.1) };
        let evaluation = evaluate(&[&record], &message).await;
        let has_passed = aligned.0 || aligned.1;
        let expected = if has_passed {
            (DmarcStatus::Pass, DmarcPolicy::None)
        } else {
            (DmarcStatus::Fail, DmarcPolicy::Reject)
        };
        assert_eq!((evaluation.status, evaluation.disposition), expected, "row {number}");
        let alignments = [evaluation.spf, evaluation.dkim].map(|result| result.expect("an alignment").is_aligned);
        assert_eq!(alignments, [aligned.0, aligned.1], "row {number}");
    }
}

#[tokio::test]
async fn alignment_details_name_the_domain_that_was_compared() {
    let message = DmarcInput {
        dkim: vec![dkim("other.net", true), dkim("mail.example.com", true)],
        ..input_with_spf("example.com", Pass, "bounce.example.com")
    };
    let evaluation = evaluate(&["_dmarc.example.com TXT v=DMARC1; p=none; aspf=s; adkim=r"], &message).await;
    let expected_spf = AlignmentResult {
        is_authenticated: true,
        is_aligned: false,
        domain: Some("bounce.example.com".to_owned()),
        mode: Strict,
    };
    let expected_dkim = AlignmentResult {
        is_authenticated: true,
        is_aligned: true,
        domain: Some("mail.example.com".to_owned()),
        mode: Relaxed,
    };
    assert_eq!((evaluation.spf, evaluation.dkim), (Some(expected_spf), Some(expected_dkim)));
    assert_eq!((evaluation.status, evaluation.status.name()), (DmarcStatus::Pass, "pass"));
}

#[tokio::test]
async fn without_an_aligned_signature_the_first_passing_one_is_reported() {
    let message = input_with_dkim("example.com", &[("bad.net", false), ("esp.net", true), ("esp2.net", true)]);
    let evaluation = evaluate(&[RELAXED_REJECT], &message).await;
    assert_eq!(evaluation.status, DmarcStatus::Fail);
    let dkim = evaluation.dkim.expect("an alignment");
    assert_eq!((dkim.is_authenticated, dkim.is_aligned, dkim.domain.as_deref()), (true, false, Some("esp.net")));
}

#[tokio::test]
async fn a_failed_signature_never_aligns() {
    let evaluation = evaluate(&[RELAXED_REJECT], &input_with_dkim("example.com", &[("example.com", false)])).await;
    assert_eq!(evaluation.status, DmarcStatus::Fail);
    assert!(evaluation.dkim.is_some_and(|dkim| !dkim.is_authenticated));
}

#[tokio::test]
async fn an_spf_pass_without_a_domain_cannot_align() {
    let mut message = input("example.com");
    message.spf.status = Pass;
    let evaluation = evaluate(&[RELAXED_REJECT], &message).await;
    assert_eq!(evaluation.status, DmarcStatus::Fail);
    assert!(evaluation.spf.is_some_and(|spf| !spf.is_authenticated));
}

#[tokio::test]
async fn a_message_without_signatures_can_pass_on_spf_alone() {
    let evaluation = evaluate(&[RELAXED_REJECT], &input_with_spf("example.com", Pass, "example.com")).await;
    assert_eq!(evaluation.status, DmarcStatus::Pass);
}

#[test]
fn strict_alignment_wants_the_same_name_and_relaxed_the_same_organization() {
    let cases = [
        ("example.com", "example.com", Strict, true),
        ("EXAMPLE.com", "example.COM.", Strict, true),
        ("a.example.com", "example.com", Strict, false),
        ("a.example.com", "b.example.com", Relaxed, true),
        ("a.example.co.uk", "b.example.co.uk", Relaxed, true),
        ("a.co.uk", "b.co.uk", Relaxed, false),
        ("", "example.com", Relaxed, false),
        ("example.com", "", Strict, false),
    ];
    for (authenticated, from, mode, expected) in cases {
        assert_eq!(is_aligned(authenticated, from, mode), expected, "{authenticated:?} {from:?} {mode:?}");
    }
}
