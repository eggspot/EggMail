use eggmail_storage::records::MessageEventType;
use eggmail_testkit::{FakeMailHost, HostAnswer, HostBehaviour, Moment};

use crate::lab::{Lab, LabOptions};
use crate::rig::{Mail, RECIPIENT, SENDER, eventually};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Greeting,
    Sender,
    Recipient,
    Data,
    EndOfData,
}

impl Stage {
    fn is_at(self, moment: Moment<'_>) -> bool {
        self == match moment {
            Moment::Greeting => Self::Greeting,
            Moment::Sender { .. } => Self::Sender,
            Moment::Recipient(_) => Self::Recipient,
            Moment::Data => Self::Data,
            Moment::EndOfData => Self::EndOfData,
            Moment::Command(_) => return false,
        }
    }
}

struct Refusal {
    stage: Stage,
    code: u16,
    enhanced_code: Option<&'static str>,
    lines: &'static [&'static str],
    is_about_the_recipient: bool,
}

const fn refusal(stage: Stage, code: u16, enhanced_code: &'static str, lines: &'static [&'static str]) -> Refusal {
    Refusal { stage, code, enhanced_code: Some(enhanced_code), lines, is_about_the_recipient: false }
}

const fn bare_refusal(stage: Stage, code: u16, lines: &'static [&'static str]) -> Refusal {
    Refusal { stage, code, enhanced_code: None, lines, is_about_the_recipient: false }
}

const fn about_the_recipient(refusal: Refusal) -> Refusal {
    Refusal { is_about_the_recipient: true, ..refusal }
}

static GMAIL: [Refusal; 4] = [
    refusal(
        Stage::EndOfData,
        550,
        "5.7.26",
        &[
            "This mail has been blocked because the sender is unauthenticated.",
            "Gmail requires all senders to authenticate with either SPF or DKIM.",
            "Authentication results: DKIM = did not pass; SPF [example.org] with ip: [203.0.113.7] = did not pass",
        ],
    ),
    refusal(
        Stage::EndOfData,
        550,
        "5.7.1",
        &[
            "Our system has detected that this message is likely unsolicited mail.",
            "To reduce the amount of spam sent to Gmail, this message has been blocked.",
        ],
    ),
    refusal(
        Stage::EndOfData,
        550,
        "5.7.1",
        &[
            "[203.0.113.7] Gmail has detected that this message is likely suspicious due to the very low",
            "reputation of the sending IP address. To best protect our users from spam, the message has been blocked.",
        ],
    ),
    about_the_recipient(refusal(
        Stage::Recipient,
        550,
        "5.1.1",
        &[
            "The email account that you tried to reach does not exist. Please try double-checking the recipient's",
            "email address for typos or unnecessary spaces.",
        ],
    )),
];

static OUTLOOK: [Refusal; 4] = [
    refusal(
        Stage::Sender,
        550,
        "5.7.1",
        &["Service unavailable, Client host [203.0.113.7] blocked using Spamhaus."],
    ),
    refusal(Stage::Recipient, 550, "5.7.606", &["Access denied, banned sending IP [203.0.113.7]."]),
    refusal(
        Stage::EndOfData,
        550,
        "5.7.509",
        &["Access denied, sending domain example.org does not pass DMARC verification."],
    ),
    about_the_recipient(refusal(
        Stage::Recipient,
        550,
        "5.1.10",
        &["RESOLVER.ADR.RecipientNotFound; Recipient not found by SMTP address lookup"],
    )),
];

static POSTFIX: [Refusal; 4] = [
    refusal(
        Stage::Sender,
        554,
        "5.7.1",
        &["Service unavailable; Client host [203.0.113.7] blocked using zen.spamhaus.org"],
    ),
    refusal(Stage::Recipient, 554, "5.7.1", &["<rcpt@dest.example>: Relay access denied"]),
    about_the_recipient(refusal(
        Stage::Recipient,
        550,
        "5.1.1",
        &["<rcpt@dest.example>: Recipient address rejected: User unknown in virtual mailbox table"],
    )),
    refusal(Stage::Data, 554, "5.5.1", &["Error: no valid recipients"]),
];

static WITHOUT_ENHANCED_CODES: [Refusal; 4] = [
    bare_refusal(Stage::Recipient, 550, &["Administrative prohibition"]),
    about_the_recipient(bare_refusal(Stage::Recipient, 550, &["Unrouteable address"])),
    bare_refusal(
        Stage::Sender,
        550,
        &["Verification failed for <sender@example.org>", "Unrouteable address", "Sender verify failed"],
    ),
    bare_refusal(Stage::EndOfData, 554, &["Transaction failed"]),
];

static AT_THE_DOOR: Refusal =
    refusal(Stage::Greeting, 554, "5.7.1", &["Service unavailable; Client host [203.0.113.7] blocked"]);

fn refuse(host: &FakeMailHost, refusal: &'static Refusal) {
    let Refusal { stage, code, enhanced_code, lines, .. } = refusal;
    let line = |line: &&str| enhanced_code.map_or_else(|| (*line).to_owned(), |enhanced| format!("{enhanced} {line}"));
    let answer = HostAnswer::lines(*code, &lines.iter().map(line).collect::<Vec<_>>());
    host.answer_with(move |moment| stage.is_at(moment).then(|| answer.clone()));
}

async fn is_bounced(refusal: &'static Refusal) {
    let what = refusal.lines[0];
    let (lab, host) = Lab::with_default_host().await;
    lab.rig.route_bounces_to_the_remote();
    refuse(&host, refusal);
    let bounced = lab.bounce(Mail::to(&[RECIPIENT])).await;
    assert_eq!((bounced.smtp_code, bounced.enhanced_code.as_deref()), (Some(refusal.code), refusal.enhanced_code));
    assert!(host.messages().is_empty(), "{what}");
    assert_eq!(lab.rig.is_suppressed(RECIPIENT).await, refusal.is_about_the_recipient, "{what}");

    eventually("the sender is told", async || !lab.rig.remote.messages_to(SENDER).is_empty()).await;
    let report = lab.rig.remote.messages_to(SENDER).remove(0);
    let text = report.text();
    assert_eq!((report.sender.as_str(), report.recipients.as_slice()), ("", &[SENDER.to_owned()][..]));
    let status = refusal.enhanced_code.map(|code| format!("Status: {code}")).unwrap_or_default();
    let code = refusal.code.to_string();
    for part in ["multipart/report", "Final-Recipient: rfc822; rcpt@dest.example", "Action: failed", &status, &code] {
        assert!(text.contains(part), "{what}: {part} in {text}");
    }
}

#[tokio::test]
async fn a_refusal_of_a_large_provider_suppresses_the_recipient_only_when_the_address_is_the_problem() {
    for refusal in GMAIL.iter().chain(&OUTLOOK) {
        is_bounced(refusal).await;
    }
}

#[tokio::test]
async fn a_refusal_of_a_common_mail_server_suppresses_the_recipient_only_when_the_address_is_the_problem() {
    for refusal in POSTFIX.iter().chain(&WITHOUT_ENHANCED_CODES).chain([&AT_THE_DOOR]) {
        is_bounced(refusal).await;
    }
}

#[tokio::test]
async fn a_recipient_refused_for_content_does_not_stop_the_others_and_stays_usable() {
    let (lab, host) = Lab::with_default_host().await;
    host.answer_with(|moment| {
        let is_blocked = matches!(moment, Moment::Recipient(address) if address.starts_with("blocked@"));
        is_blocked.then(|| HostAnswer::reply("550 5.7.1 this message is likely unsolicited mail and was blocked"))
    });
    let message_id = lab.rig.send_to(&["blocked@dest.example", "fine@dest.example"]).await;
    let delivered = lab.rig.event(message_id, MessageEventType::Delivered).await;
    lab.rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!(delivered.recipient.as_deref(), Some("fine@dest.example"));
    assert_eq!(host.only_message().recipients, ["fine@dest.example"]);
    assert!(!lab.rig.is_suppressed("blocked@dest.example").await);
}

#[tokio::test]
async fn a_host_that_refuses_the_connection_leaves_the_message_to_the_next_one() {
    let lab = Lab::start(LabOptions::default()).await;
    let first = lab.add_host("a.multi.example", HostBehaviour::default()).await;
    let second = lab.add_host("b.multi.example", HostBehaviour::default()).await;
    lab.rig.dns.mx("multi.example", 10, "a.multi.example").mx("multi.example", 20, "b.multi.example");
    refuse(&first, &AT_THE_DOOR);
    let delivered = lab.deliver("rcpt@multi.example").await;
    assert_eq!(delivered.mx_host.as_deref(), Some("b.multi.example"));
    assert_eq!((first.connection_count(), second.messages().len()), (1, 1));
}
