use eggmail_dsn::{DeliveryAction, DeliveryReport, MissingRecipients, ReportedRecipient, ReturnedContent};
use eggmail_mime::downgrade::{EightBitDowngrade, downgrade_eight_bit};
use eggmail_mime::inspection::{has_eight_bit_body, has_utf8_headers, has_valid_utf8_headers, inspect};
use eggmail_mime::limits::MimeLimits;
use eggmail_mime::part::MimeMessage;
use mail_parser::MessageParser;
use time::Duration;
use time::macros::offset;

use crate::support::{NOW, ORIGINAL, bytes_of, email, failure_report, read_report, recipient, report_about};

const USER_UNKNOWN: &str = "550 5.1.1 <rcpt@dest.example>: Recipient address rejected: User unknown";
const NO_SMTPUTF8: &str = "553 5.6.7 the receiving server does not support SMTPUTF8";
const INTERNATIONAL_ORIGINAL: &str = "From: Jürgen <j@example.org>\r\nTo: rcpt@dest.example\r\nSubject: Grüße\r\n\
    Message-ID: <u@example.org>\r\n\r\nGrüße aus München\r\n";

struct ReportPart {
    mime_type: String,
    text: String,
}

fn parts_of(report: &[u8]) -> Vec<ReportPart> {
    let message = MimeMessage::parse(report);
    assert_eq!(message.root().content_type().mime_type(), "multipart/report");
    let read = |part: &eggmail_mime::part::MimePart<'_>| ReportPart {
        mime_type: part.content_type().mime_type(),
        text: String::from_utf8(part.decoded_body().into_owned()).expect("a UTF-8 part"),
    };
    let parts: Vec<ReportPart> = message.root().children().iter().map(read).collect();
    assert_eq!(parts.len(), 3);
    parts
}

fn international_report(address: &str) -> DeliveryReport<'static> {
    report_about(vec![recipient(address, "5.6.7", NO_SMTPUTF8)], ORIGINAL)
}

#[test]
fn a_failure_report_has_these_exact_bytes() {
    let expected = "From: Mail Delivery System <mailer-daemon@mx.eggmail.test>\r\n\
        To: <sender@example.org>\r\n\
        Subject: Undelivered Mail Returned to Sender\r\n\
        Date: Mon, 12 Oct 2026 08:00:00 +0000\r\n\
        Message-ID: <dsn-fixedtoken@mx.eggmail.test>\r\n\
        Auto-Submitted: auto-replied\r\n\
        MIME-Version: 1.0\r\n\
        Content-Type: multipart/report; report-type=delivery-status;\r\n\
        \tboundary=\"=_dsn_fixedtoken\"\r\n\
        \r\n\
        This is a MIME-encapsulated message.\r\n\
        \r\n\
        --=_dsn_fixedtoken\r\n\
        Content-Type: text/plain; charset=utf-8\r\n\
        Content-Transfer-Encoding: 7bit\r\n\
        \r\n\
        This is the mail system at host mx.eggmail.test.\r\n\
        \r\n\
        I'm sorry to have to inform you that your message could not be delivered to one or more recipients. \
        It was not accepted by the destination mail system, and no further delivery attempts will be made.\r\n\
        \r\n\
        Recipients:\r\n\
        \x20 <rcpt@dest.example>: 5.1.1 (550 User unknown)\r\n\
        \r\n\
        --=_dsn_fixedtoken\r\n\
        Content-Type: message/delivery-status\r\n\
        \r\n\
        Reporting-MTA: dns; mx.eggmail.test\r\n\
        Original-Envelope-Id: QQ314159\r\n\
        Arrival-Date: Mon, 12 Oct 2026 06:00:00 +0000\r\n\
        \r\n\
        Original-Recipient: rfc822; first@dest.example\r\n\
        Final-Recipient: rfc822; rcpt@dest.example\r\n\
        Action: failed\r\n\
        Status: 5.1.1\r\n\
        Remote-MTA: dns; mx.dest.example\r\n\
        Diagnostic-Code: smtp; 550 User unknown\r\n\
        Last-Attempt-Date: Mon, 12 Oct 2026 07:59:00 +0000\r\n\
        \r\n\
        --=_dsn_fixedtoken\r\n\
        Content-Type: text/rfc822-headers\r\n\
        Content-Transfer-Encoding: 8bit\r\n\
        \r\n\
        From: sender@example.org\r\n\
        To: rcpt@dest.example\r\n\
        Subject: Hello\r\n\
        Message-ID: <abc@example.org>\r\n\
        \r\n\
        --=_dsn_fixedtoken--\r\n";
    let mut report = failure_report("550 User unknown");
    report.original_envelope_id = Some("QQ314159".to_owned());
    report.recipients[0].original_recipient = Some("first@dest.example".to_owned());
    assert_eq!(String::from_utf8(bytes_of(&report)).expect("an ASCII report"), expected);
}

#[test]
fn a_failure_report_reads_as_a_report_in_an_independent_parser() {
    let content = bytes_of(&failure_report(USER_UNKNOWN));
    let message = MessageParser::default().parse(&content).expect("a message");
    assert_eq!(message.subject(), Some("Undelivered Mail Returned to Sender"));
    let sender = message.from().and_then(|from| from.first()).expect("a sender");
    assert_eq!(sender.address(), Some("mailer-daemon@mx.eggmail.test"));
    let to = message.to().and_then(|to| to.first()).expect("a recipient");
    assert_eq!(to.address(), Some("sender@example.org"));
    let root = message.root_part();
    let report_type = root.content_type().and_then(|content_type| content_type.attribute("report-type"));
    assert_eq!(report_type, Some("delivery-status"));
    let types: Vec<(&str, Option<&str>)> = root
        .children()
        .map(|part| part.content_type().map_or(("", None), |found| (found.ctype(), found.subtype())))
        .collect();
    assert_eq!(
        types,
        [("text", Some("plain")), ("message", Some("delivery-status")), ("text", Some("rfc822-headers"))]
    );
}

#[test]
fn a_full_return_has_the_whole_message() {
    let report = DeliveryReport { returned_content: ReturnedContent::Full, ..failure_report(USER_UNKNOWN) };
    let parts = parts_of(&bytes_of(&report));
    assert_eq!(parts[2].mime_type, "message/rfc822");
    assert!(parts[2].text.ends_with("Body line 2\r\n"));
}

#[test]
fn a_long_message_is_returned_up_to_a_line_end() {
    let line = format!("{}\r\n", "x".repeat(69));
    let original = format!("Subject: x\r\n\r\n{}", line.repeat(3000));
    let recipients = vec![ReportedRecipient::new(email("r@d.example"), "5.1.1")];
    let mut report = report_about(recipients, original.as_bytes());
    report.returned_content = ReturnedContent::Full;
    report.max_returned_bytes = 5000;
    let content = bytes_of(&report);
    assert!(content.len() < 12_000);
    let returned = &parts_of(&content)[2].text;
    assert!(returned.len() > 4900 && returned.len() <= 5000);
    assert!(original.starts_with(returned.as_str()));
    let last_line = returned.trim_end().rsplit("\r\n").next();
    assert_eq!(last_line, Some(line.trim_end()));
}

#[test]
fn every_action_has_its_own_subject() {
    let cases = [
        (DeliveryAction::Delayed, "Delayed Mail (still being retried)", "delayed"),
        (DeliveryAction::Delivered, "Successful Mail Delivery Report", "delivered"),
        (DeliveryAction::Relayed, "Mail Delivery Status Report", "relayed"),
        (DeliveryAction::Expanded, "Mail Delivery Status Report", "expanded"),
    ];
    for (action, subject, name) in cases {
        let content = bytes_of(&DeliveryReport { action, ..failure_report(USER_UNKNOWN) });
        let status = &parts_of(&content)[1].text;
        assert!(String::from_utf8_lossy(&content).contains(&format!("\r\nSubject: {subject}\r\n")));
        assert!(status.contains(&format!("\r\nAction: {name}\r\n")));
        let retries = status.contains("\r\nWill-Retry-Until: Tue, 13 Oct 2026 08:00:00 +0000\r\n");
        assert_eq!(retries, action == DeliveryAction::Delayed);
    }
}

#[test]
fn dates_are_written_in_utc() {
    let mut report = failure_report(USER_UNKNOWN);
    report.reported_at = NOW.to_offset(offset!(+7));
    assert!(String::from_utf8_lossy(&bytes_of(&report)).contains("\r\nDate: Mon, 12 Oct 2026 08:00:00 +0000\r\n"));
}

#[test]
fn hostile_remote_text_adds_no_field_and_no_part() {
    let hostile = "550 nope\r\nBcc: attacker@evil.example\r\n\r\n--=_dsn_fixedtoken\r\nContent-Type: text/html\r\n\r\n<script>";
    let mut report = failure_report(hostile);
    report.recipients[0].status = "5.1.1\r\nX-Status: 1".to_owned();
    report.recipients[0].remote_mta = Some("mx\r\nX-Remote: 1".to_owned());
    report.recipients[0].original_recipient = Some("a@b\r\nX-Original: 1".to_owned());
    report.original_envelope_id = Some("id\r\nX-Envelope: 1".to_owned());
    report.reporting_mta = "mx.test>\r\nX-Reporting: 1".to_owned();
    let content = bytes_of(&report);
    let message = MimeMessage::parse(&content);
    for name in ["Bcc", "X-Reporting"] {
        assert_eq!(message.headers().first_value_named(name), None);
    }

    for part in parts_of(&content) {
        assert!(!part.text.lines().any(|line| line.starts_with("X-") || line.starts_with("Bcc")), "{}", part.text);
    }
}

#[test]
fn text_beyond_ascii_is_base64_in_the_part_for_people() {
    let recipients = vec![recipient("üser@bücher.example", "5.1.1", "550 Käse unbekannt")];
    let content = bytes_of(&report_about(recipients, ORIGINAL));
    assert!(parts_of(&content)[0].text.contains("550 Käse unbekannt"));
    let theirs = MessageParser::default().parse(&content).expect("a message");
    assert!(theirs.body_text(0).expect("a text part").contains("550 Käse unbekannt"));
}

#[test]
fn an_international_recipient_makes_the_status_part_global() {
    let mut report = international_report("пользователь@dest.example");
    report.recipients.push(recipient("plain@dest.example", "5.6.7", NO_SMTPUTF8));
    let content = bytes_of(&report);
    let parts = parts_of(&content);
    assert_eq!(parts[1].mime_type, "message/global-delivery-status");
    assert!(parts[1].text.contains("\r\nFinal-Recipient: utf-8; пользователь@dest.example\r\n"));
    assert!(parts[1].text.contains("\r\nFinal-Recipient: rfc822; plain@dest.example\r\n"));
    assert_eq!(parts[2].mime_type, "text/rfc822-headers");
    let read = read_report(&content);
    let recipients = &read.delivery_status().expect("a delivery status").recipients;
    assert_eq!(recipients.len(), 2);
    assert_eq!(recipients[0].final_recipient.as_deref(), Some("пользователь@dest.example"));
    assert_eq!(recipients[0].status.as_deref(), Some("5.6.7"));
    assert!(recipients[0].is_permanent_failure());
}

#[test]
fn any_text_beyond_ascii_makes_the_status_part_global() {
    type Change = fn(&mut DeliveryReport<'_>);
    let changes: [(Change, &str); 4] = [
        (
            |report| report.recipients[0].diagnostic = Some("550 nicht gefunden: Käse".to_owned()),
            "Diagnostic-Code: smtp; 550 nicht gefunden: Käse",
        ),
        (
            |report| report.recipients[0].original_recipient = Some("jürgen@dest.example".to_owned()),
            "Original-Recipient: utf-8; jürgen@dest.example",
        ),
        (|report| report.original_envelope_id = Some("Käse".to_owned()), "Original-Envelope-Id: Käse"),
        (|report| report.reporting_mta = "bücher.example".to_owned(), "Reporting-MTA: dns; bücher.example"),
    ];
    for (change, field) in changes {
        let mut report = failure_report(USER_UNKNOWN);
        change(&mut report);
        let status = &parts_of(&bytes_of(&report))[1];
        assert_eq!(status.mime_type, "message/global-delivery-status", "{field}");
        assert!(status.text.contains(&format!("{field}\r\n")), "{}", status.text);
        assert!(status.text.contains("Final-Recipient: rfc822; rcpt@dest.example\r\n"));
    }
}

#[test]
fn a_report_about_ascii_recipients_is_all_ascii() {
    let content = bytes_of(&failure_report(USER_UNKNOWN));
    assert_eq!(parts_of(&content)[1].mime_type, "message/delivery-status");
    assert!(!has_eight_bit_body(&content) && !has_utf8_headers(&content));
}

#[test]
fn reports_have_line_endings_that_can_be_sent() {
    for report in [failure_report(USER_UNKNOWN), international_report("пользователь@dest.example")] {
        let inspection = inspect(&bytes_of(&report));
        assert!(!inspection.has_bare_lf && !inspection.has_bare_cr && !inspection.has_nul);
        assert!(inspection.longest_body_line <= 998);
    }
}

#[test]
fn an_original_with_utf8_headers_is_returned_as_a_global_message() {
    let recipients = || vec![recipient("rcpt@dest.example", "5.1.1", USER_UNKNOWN)];
    let mut report = report_about(recipients(), INTERNATIONAL_ORIGINAL.as_bytes());
    let headers_only = parts_of(&bytes_of(&report));
    assert_eq!(headers_only[1].mime_type, "message/global-delivery-status");
    assert_eq!(headers_only[2].mime_type, "message/global-headers");
    assert!(headers_only[2].text.contains("Subject: Grüße"));
    assert!(!headers_only[2].text.contains("aus München"));

    report.returned_content = ReturnedContent::Full;
    let full = parts_of(&bytes_of(&report));
    assert_eq!(full[2].mime_type, "message/global");
    assert!(full[2].text.contains("aus München"));
}

#[test]
fn an_international_sender_puts_utf8_in_the_headers() {
    let report = DeliveryReport { to: email("пользователь@example.org"), ..failure_report(USER_UNKNOWN) };
    let content = bytes_of(&report);
    assert!(has_valid_utf8_headers(&content));
    let headers = String::from_utf8_lossy(MimeMessage::parse(&content).headers().header_block()).into_owned();
    assert!(headers.contains("To: <пользователь@example.org>"));
}

#[test]
fn a_global_report_still_reads_after_the_conversion_to_seven_bits() {
    let content = bytes_of(&international_report("пользователь@dest.example"));
    let EightBitDowngrade::Downgraded(converted) = downgrade_eight_bit(&content, &MimeLimits::default()) else {
        panic!("the report has 8-bit parts that can be converted");
    };
    assert!(converted.is_ascii());
    let read = read_report(&converted);
    let recipients = &read.delivery_status().expect("a delivery status").recipients;
    assert_eq!(recipients[0].final_recipient.as_deref(), Some("пользователь@dest.example"));
    assert!(recipients[0].is_permanent_failure());
}

#[test]
fn control_characters_become_spaces_and_long_text_ends_between_characters() {
    let padding = "x".repeat(866);
    let diagnostic = format!("550 5.1.1 bad\u{202E}txt.exe\u{7}\u{85}\u{2067}mix {padding}\u{1F600}\u{1F600}");
    let recipients = vec![recipient("rcpt@dest.example", "5.1.1", &diagnostic)];
    let content = bytes_of(&report_about(recipients, ORIGINAL));
    let parts = parts_of(&content);
    for part in &parts[..2] {
        assert!(part.text.contains("550 5.1.1 bad txt.exe   mix "), "{}", part.text);
        assert!(!part.text.contains(['\u{202E}', '\u{2067}', '\u{7}', '\u{85}', '\u{FFFD}']));
    }

    let line = parts[1].text.lines().find(|line| line.starts_with("Diagnostic-Code")).expect("a diagnostic");
    let kept = line.strip_prefix("Diagnostic-Code: smtp; ").expect("an SMTP diagnostic");
    assert!((897..=900).contains(&kept.len()), "{} bytes", kept.len());
}

#[test]
fn a_line_longer_than_the_limit_is_not_cut_inside_a_character() {
    let original = format!("X-Long: {}\r\n\r\nbody", "é".repeat(3000));
    let recipients = vec![recipient("rcpt@dest.example", "5.1.1", USER_UNKNOWN)];
    for max_returned_bytes in [1000, 1001] {
        let report =
            DeliveryReport { max_returned_bytes, ..report_about(recipients.clone(), original.as_bytes()) };
        let returned = &parts_of(&bytes_of(&report))[2].text;
        assert_eq!(returned.trim_end(), &original[..1000]);
    }
}

#[test]
fn a_report_without_an_original_is_complete() {
    let recipients = vec![recipient("rcpt@dest.example", "5.1.1", USER_UNKNOWN)];
    let content = bytes_of(&report_about(recipients, b""));
    assert_eq!(parts_of(&content)[2].text.trim_end(), "");
    assert!(read_report(&content).delivery_status().is_some());
}

#[test]
fn every_report_without_a_chosen_token_has_its_own_boundary() {
    let build = || bytes_of(&DeliveryReport { token: None, ..failure_report(USER_UNKNOWN) });
    let (first, second) = (build(), build());
    assert_ne!(first, second);
    assert_eq!((parts_of(&first).len(), parts_of(&second).len()), (3, 3));
}

#[test]
fn a_report_needs_a_recipient() {
    assert_eq!(report_about(vec![], ORIGINAL).to_bytes(), Err(MissingRecipients));
}

#[test]
fn a_report_that_retries_says_until_when() {
    let mut report = DeliveryReport { action: DeliveryAction::Delayed, ..failure_report(USER_UNKNOWN) };
    report.recipients[0].will_retry_until = Some(NOW + Duration::days(4));
    let read = read_report(&bytes_of(&report));
    let recipient = &read.delivery_status().expect("a delivery status").recipients[0];
    assert!(recipient.is_delay());
    assert_eq!(recipient.will_retry_until.as_deref(), Some("Fri, 16 Oct 2026 08:00:00 +0000"));
}
