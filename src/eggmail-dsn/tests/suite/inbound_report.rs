use eggmail_dsn::ReportContent;
use eggmail_dsn::inbound_report::{MAX_FIELD_CHARACTERS, MAX_RECIPIENTS};

use crate::support::{bytes_of, failure_report, read_report};

const POSTFIX_REPORT: &str = "From: MAILER-DAEMON@remote.example
To: bounce@eggmail.test
Subject: Undelivered Mail Returned to Sender
Auto-Submitted: auto-replied
Content-Type: multipart/report; report-type=delivery-status; boundary=\"BB\"

--BB
Content-Type: text/plain

Could not deliver.
--BB
Content-Type: message/delivery-status

Reporting-MTA: dns; remote.example
Arrival-Date: Mon, 12 Oct 2026 08:00:00 +0000

Final-Recipient: rfc822; a@dest.example
Original-Recipient: rfc822;a@dest.example
Action: failed
Status: 5.2.2
Diagnostic-Code: smtp; 552 5.2.2 mailbox
 full

Final-Recipient: rfc822; b@dest.example
Action: delayed
Status: 4.4.1
Will-Retry-Until: Tue, 13 Oct 2026 08:00:00 +0000
--BB
Content-Type: text/rfc822-headers

Message-ID: <orig@eggmail.test>
Subject: x
--BB--
";

const COMPLAINT: &str = "From: fbl@isp.example
To: bounce@eggmail.test
Subject: FW: spam
Content-Type: multipart/report; report-type=feedback-report; boundary=\"FF\"

--FF
Content-Type: text/plain

This is an abuse report.
--FF
Content-Type: message/feedback-report

Feedback-Type: Abuse
User-Agent: SomeISP/1.0
Version: 1
Original-Rcpt-To: <victim@isp.example>
Source-IP: 192.0.2.10
--FF
Content-Type: message/rfc822

From: news@example.com
Message-ID: <m1@eggmail.test>
Subject: Offer

body
--FF--
";

fn message(text: &str) -> Vec<u8> {
    text.replace('\n', "\r\n").into_bytes()
}

fn status_report(fields: &str) -> Vec<u8> {
    message(&format!(
        "Content-Type: multipart/report; report-type=delivery-status; boundary=\"B\"\n\n\
         --B\nContent-Type: message/delivery-status\n\n{fields}\n--B--\n"
    ))
}

#[test]
fn our_own_report_reads_back() {
    let report = read_report(&bytes_of(&failure_report("550 5.1.1 User unknown")));
    assert!(report.is_auto_generated);
    let status = report.delivery_status().expect("a delivery status");
    assert_eq!(status.reporting_mta.as_deref(), Some("mx.eggmail.test"));
    assert_eq!(status.original_message_id.as_deref(), Some("<abc@example.org>"));
    let [recipient] = status.recipients.as_slice() else {
        panic!("one recipient was reported");
    };
    assert_eq!(recipient.final_recipient.as_deref(), Some("rcpt@dest.example"));
    assert_eq!(recipient.action, "failed");
    assert_eq!(recipient.status.as_deref(), Some("5.1.1"));
    assert_eq!(recipient.diagnostic.as_deref(), Some("550 5.1.1 User unknown"));
    assert_eq!(recipient.remote_mta.as_deref(), Some("mx.dest.example"));
    assert!(recipient.is_permanent_failure() && !recipient.is_transient_failure() && !recipient.is_delay());
}

#[test]
fn folded_fields_and_several_recipients_are_read() {
    let report = read_report(&message(POSTFIX_REPORT));
    let status = report.delivery_status().expect("a delivery status");
    assert_eq!(status.original_message_id.as_deref(), Some("<orig@eggmail.test>"));
    let [failed, delayed] = status.recipients.as_slice() else {
        panic!("two recipients were reported");
    };
    assert_eq!(failed.diagnostic.as_deref(), Some("552 5.2.2 mailbox full"));
    assert_eq!(failed.original_recipient.as_deref(), Some("a@dest.example"));
    assert!(delayed.is_delay() && !delayed.is_permanent_failure());
    assert_eq!(delayed.will_retry_until.as_deref(), Some("Tue, 13 Oct 2026 08:00:00 +0000"));
}

#[test]
fn a_complaint_is_read() {
    let report = read_report(&message(COMPLAINT));
    assert!(!report.is_auto_generated);
    let feedback = report.feedback().expect("a feedback report");
    assert_eq!(feedback.feedback_type.as_deref(), Some("abuse"));
    assert_eq!(feedback.original_recipient.as_deref(), Some("victim@isp.example"));
    assert_eq!(feedback.source_ip.as_deref(), Some("192.0.2.10"));
    assert_eq!(feedback.original_message_id.as_deref(), Some("<m1@eggmail.test>"));
}

#[test]
fn a_complaint_without_the_original_names_it_by_its_envelope_id() {
    let without_original = COMPLAINT
        .replace("Message-ID: <m1@eggmail.test>\n", "")
        .replace("Version: 1\n", "Version: 1\nOriginal-Envelope-Id: env-1\n");
    let report = read_report(&message(&without_original));
    let feedback = report.feedback().expect("a feedback report");
    assert_eq!(feedback.original_message_id.as_deref(), Some("env-1"));
}

#[test]
fn any_other_message_is_unrecognized() {
    for text in [
        "",
        "garbage without headers",
        "Subject: out of office\n\nI am away.\n",
        "Content-Type: multipart/report; report-type=delivery-status; boundary=\"x\"\n\n\
         --x\nContent-Type: text/plain\n\nno status part\n--x--\n",
        "Content-Type: multipart/report; report-type=delivery-status; boundary=\"x\"\n\n\
         --x\nContent-Type: message/delivery-status\n\n\n--x--\n",
        "Content-Type: multipart/report; report-type=other; boundary=\"x\"\n\n--x--\n",
        "Content-Type: multipart/report; report-type=delivery-status\n\nno boundary",
        "Content-Type: multipart/report\n\nno type",
    ] {
        let report = read_report(&message(text));
        assert_eq!(report.content, ReportContent::Unrecognized, "{text:?}");
        assert!(!report.is_auto_generated);
    }
}

#[test]
fn an_automatic_reply_is_known_by_its_header() {
    for (value, expected) in [
        ("auto-replied", true),
        ("auto-generated", true),
        ("no", false),
        (" No ", false),
        ("NO; x", false),
        ("é", true),
    ] {
        let report = read_report(&message(&format!("Auto-Submitted: {value}\nSubject: x\n\naway\n")));
        assert_eq!(report.is_auto_generated, expected, "{value:?}");
    }
}

#[test]
fn a_report_names_a_limited_number_of_recipients() {
    let recipients: String = (0..3 * MAX_RECIPIENTS)
        .map(|i| format!("Final-Recipient: rfc822; u{i}@x.example\nAction: failed\nStatus: 5.1.1\n\n"))
        .collect();
    let report = read_report(&status_report(&format!("Reporting-MTA: dns; m\n\n{recipients}")));
    let status = report.delivery_status().expect("a delivery status");
    assert_eq!(status.recipients.len(), MAX_RECIPIENTS);
}

#[test]
fn a_long_field_is_cut() {
    let folded = " more text".repeat(20).replace(' ', "\n ");
    for value in ["x".repeat(5000), folded.repeat(50)] {
        let fields = format!("Reporting-MTA: dns; m\n\nAction: failed\nDiagnostic-Code: smtp; \u{7}bell {value}");
        let report = read_report(&status_report(&fields));
        let status = report.delivery_status().expect("a delivery status");
        let diagnostic = status.recipients[0].diagnostic.as_deref().expect("a diagnostic");
        assert!(diagnostic.starts_with("bell "), "{diagnostic:?}");
        assert!(diagnostic.chars().count() <= MAX_FIELD_CHARACTERS);
    }
}

#[test]
fn only_an_enhanced_status_code_is_a_status() {
    let cases = [
        ("5.1.1", Some("5.1.1")),
        ("4.4.1 (timeout)", Some("4.4.1")),
        ("2.0.0", Some("2.0.0")),
        ("5.999.999", Some("5.999.999")),
        ("9.9.9", None),
        ("5.1", None),
        ("5.1.1.1", None),
        ("5..1", None),
        ("5.1.1000", None),
        ("5.1.x", None),
        ("55.1.1", None),
        ("", None),
    ];
    for (value, expected) in cases {
        let fields = format!("Reporting-MTA: dns; m\n\nAction: failed\nStatus: {value}");
        let report = read_report(&status_report(&fields));
        let status = report.delivery_status().expect("a delivery status");
        assert_eq!(status.recipients[0].status.as_deref(), expected, "{value:?}");
    }
}

#[test]
fn control_characters_never_leave_the_report() {
    let fields = "Reporting-MTA: dns; mx\rinjected\n\nFinal-Recipient: rfc822; a\r@x.example\n\
         Original-Recipient: rfc822; o\u{1}@x.example\nAction: fa\riled\nStatus: 5.1.1\nRemote-MTA: dns; r\u{7f}.example";
    let report = read_report(&status_report(fields));
    let status = report.delivery_status().expect("a delivery status");
    let recipient = &status.recipients[0];
    assert_eq!(status.reporting_mta.as_deref(), Some("mx injected"));
    assert_eq!(recipient.final_recipient.as_deref(), Some("a @x.example"));
    assert_eq!(recipient.original_recipient.as_deref(), Some("o @x.example"));
    assert_eq!(recipient.remote_mta.as_deref(), Some("r .example"));
    assert_eq!(recipient.action, "fa");
}

#[test]
fn the_first_of_a_repeated_field_counts() {
    let fields = "Reporting-MTA: dns; first\nreporting-mta: dns; second\n folded\n\n\
        Action: failed\nStatus: 5.1.1\nSTATUS: 4.1.1\nnot a field\n continued\n: no name";
    let report = read_report(&status_report(fields));
    let status = report.delivery_status().expect("a delivery status");
    assert_eq!(status.reporting_mta.as_deref(), Some("first"));
    assert_eq!(status.recipients[0].status.as_deref(), Some("5.1.1"));
}

#[test]
fn a_group_without_an_action_is_no_recipient() {
    let fields = "Reporting-MTA: dns; m\n\nFinal-Recipient: rfc822; a@x.example\n\nAction: failed\nStatus: 5.1.1";
    let report = read_report(&status_report(fields));
    assert_eq!(report.delivery_status().expect("a delivery status").recipients.len(), 1);
}
