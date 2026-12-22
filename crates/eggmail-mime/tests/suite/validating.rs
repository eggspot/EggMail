use eggmail_mime::validation::{
    IssueSeverity, MessageIssueCode, MessageValidation, MessageValidationOptions, validate,
};
use eggmail_mime::{MimeAnomalies, MimeLimits};
use eggmail_testkit::Random;

use crate::support::{SIMPLE_MESSAGE, crlf};

fn check(raw: &[u8]) -> MessageValidation {
    validate(raw, &MimeLimits::default(), &MessageValidationOptions::default())
}

fn check_text(text: &str) -> MessageValidation {
    check(&crlf(text))
}

#[test]
fn a_clean_message_has_no_issue() {
    let result = check_text(SIMPLE_MESSAGE);
    assert_eq!(result.issues, []);
    assert_eq!(result.worst_severity(), None);
    assert_eq!(result.header_count, 7);
}

#[test]
fn a_missing_from_header_is_an_error() {
    let result =
        check_text("Subject: x\nDate: Mon, 05 Oct 2026 14:03:09 +0000\nMessage-ID: <a@b>\n\nbody");
    assert!(result.has(MessageIssueCode::MissingFrom));
    assert!(result.has_errors());
}

#[test]
fn a_header_that_may_occur_once_is_reported_when_repeated() {
    let headers = [
        ("From", "a@example.com"),
        ("Subject", "s"),
        ("Date", "Mon, 05 Oct 2026 14:03:09 +0000"),
        ("To", "x@example.net"),
        ("Message-ID", "<a@b>"),
        ("Content-Type", "text/plain"),
        ("Reply-To", "x@example.net"),
        ("MIME-Version", "1.0"),
    ];
    let block: String = headers.iter().map(|(name, value)| format!("{name}: {value}\n")).collect();
    for (name, value) in headers {
        let result = check_text(&format!("{block}{name}: {value}\n\nbody"));
        let repeated: Vec<_> = result
            .issues
            .iter()
            .filter(|issue| issue.code == MessageIssueCode::DuplicateSingletonHeader)
            .map(|issue| (issue.header_name, issue.severity))
            .collect();
        assert_eq!(repeated, [(Some(name), IssueSeverity::Error)], "{name}");
    }

    let result = check_text("From: a@example.com\nReceived: a\nReceived: b\nX-Foo: 1\nX-Foo: 2\n\nbody");
    assert!(!result.has(MessageIssueCode::DuplicateSingletonHeader));
    assert_eq!(result.received_count, 2);
}

#[test]
fn irregular_text_messages_are_reported() {
    use MessageIssueCode as Code;
    let long = "a".repeat(1500);
    let long_subject = format!("From: a@example.com\nSubject: {long}\n\nx");
    let long_body = format!("From: a@example.com\n\n{long}");
    let cases = [
        ("From: not an address at all\n\nx", Code::InvalidFrom, IssueSeverity::Error),
        ("From: a@example.com, b@example.com\n\nx", Code::MultipleFromWithoutSender, IssueSeverity::Warning),
        ("From: a@example.com\n\nx", Code::MissingDate, IssueSeverity::Info),
        ("From: a@example.com\n\nx", Code::MissingMessageId, IssueSeverity::Info),
        ("From: a@example.com\nDate: yesterday\n\nx", Code::InvalidDate, IssueSeverity::Warning),
        ("From: a@example.com\nthis is junk\n\nx", Code::MalformedHeader, IssueSeverity::Error),
        ("From: a@example.com\nSubject: x", Code::NoHeaderBodySeparator, IssueSeverity::Warning),
        ("From: a@example.com\nSubject: café\n\nx", Code::Utf8Headers, IssueSeverity::Info),
        ("From: a@example.com\n\ncafé", Code::EightBitBody, IssueSeverity::Info),
        ("From: a@example.com\nSubject: x\0\n\nbody", Code::NulInHeaders, IssueSeverity::Error),
        ("From: a@example.com\n\nbo\0dy", Code::NulInBody, IssueSeverity::Warning),
        ("From: a@example.com\n\nbo\rdy", Code::BareCarriageReturn, IssueSeverity::Error),
        (&long_subject, Code::HeaderLineTooLong, IssueSeverity::Error),
        (&long_body, Code::BodyLineTooLong, IssueSeverity::Warning),
    ];
    for (text, code, severity) in cases {
        let result = check_text(text);
        let found = result.issues.iter().find(|issue| issue.code == code);
        assert_eq!(found.map(|issue| issue.severity), Some(severity), "{code:?}: {:?}", result.issues);
    }

    assert!(check(b"From: a@example.com\nSubject: x\n\nbody\n").has(Code::BareLineFeed));
    let with_sender = check_text("From: a@example.com, b@example.com\nSender: a@example.com\n\nx");
    assert!(!with_sender.has(Code::MultipleFromWithoutSender));
}

#[test]
fn header_limits_are_reported() {
    let fields: String = (0..300).map(|i| format!("X-{i}: v\n")).collect();
    let raw = crlf(&format!("From: a@example.com\n{fields}\nbody"));
    let options = MessageValidationOptions::default();
    let few = MimeLimits { max_header_count: 100, ..MimeLimits::default() };
    assert!(validate(&raw, &few, &options).has(MessageIssueCode::TooManyHeaders));
    let small = MimeLimits { max_header_bytes: 500, ..MimeLimits::default() };
    assert!(validate(&raw, &small, &options).has(MessageIssueCode::HeaderBlockTooLarge));
}

#[test]
fn a_message_with_very_many_received_headers_is_probably_looping() {
    let raw = crlf(&format!("From: a@example.com\n{}\nx", "Received: from a by b\n".repeat(120)));
    assert!(check(&raw).has(MessageIssueCode::TooManyReceivedHeaders));
    let patient = MessageValidationOptions { max_received_headers: 500, ..MessageValidationOptions::default() };
    assert!(!validate(&raw, &MimeLimits::default(), &patient).has(MessageIssueCode::TooManyReceivedHeaders));
}

#[test]
fn the_mime_structure_is_checked_unless_that_is_turned_off() {
    let raw = crlf("From: a@example.com\nContent-Type: multipart/mixed; boundary=B\n\n--B\n\nx\n");
    let result = check(&raw);
    assert!(result.has(MessageIssueCode::MimeStructure));
    assert!(result.anomalies.has_any(MimeAnomalies::MISSING_CLOSE_DELIMITER));
    let headers_only = MessageValidationOptions { check_mime_structure: false, ..MessageValidationOptions::default() };
    assert!(!validate(&raw, &MimeLimits::default(), &headers_only).has(MessageIssueCode::MimeStructure));
}

#[test]
fn random_bytes_can_be_validated() {
    let mut random = Random::new(7);
    for _ in 0..300 {
        let length = random.below(400);
        let raw = random.bytes(length);
        assert!(!check(&raw).issues.is_empty());
    }
}
