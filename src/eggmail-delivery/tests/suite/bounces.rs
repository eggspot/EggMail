use std::time::Duration;

use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{MessageEventType, MessageSource};

use crate::rig::{Mail, RECIPIENT, Rig, RigOptions, SENDER, eventually};

async fn failing_rig(smtp: bool, api: bool) -> Rig {
    let mut options = RigOptions::default();
    options.delivery.reports_bounces_of_smtp_submissions = smtp;
    options.delivery.reports_bounces_of_api_submissions = api;
    let rig = Rig::start(options).await;
    rig.route_bounces_to_the_remote();
    rig.remote.answer_recipients(|recipient| {
        recipient.starts_with("rcpt@").then(|| Reply::new(550, Some("5.1.1"), "no such user"))
    });
    rig
}

#[tokio::test]
async fn a_bounce_is_sent_only_to_a_real_sender_of_submitted_mail_and_only_where_it_is_switched_on() {
    use MessageSource::{Api, Bounce, Forward, Gateway, Smtp, System};
    let cases = [
        (SENDER, Smtp, true, false, true),
        (SENDER, Smtp, false, true, false),
        (SENDER, Api, true, false, false),
        (SENDER, Api, false, true, true),
        ("", Smtp, true, true, false),
        ("", Api, true, true, false),
        (SENDER, Bounce, true, true, false),
        ("", Bounce, true, true, false),
        (SENDER, System, true, true, false),
        (SENDER, Forward, true, true, false),
        ("", Forward, true, true, false),
        (SENDER, Gateway, false, false, true),
        ("", Gateway, true, true, false),
    ];
    for (from, source, smtp, api, is_reported) in cases {
        let rig = failing_rig(smtp, api).await;
        let mail = Mail { from: from.to_owned(), source, ..Mail::to(&[RECIPIENT]) };
        let message_id = rig.send(mail).await;
        rig.event(message_id, MessageEventType::Bounced).await;
        eventually("everything is sent", async || rig.waiting().await == 0).await;
        let reports = rig.remote.messages().len();
        assert_eq!(reports, usize::from(is_reported), "{from:?} {} {smtp} {api}", source.name());
    }
}

#[tokio::test]
async fn a_bounce_goes_to_the_envelope_sender_alone_whatever_the_headers_say() {
    let hostile = "From: ceo@victim.test\r\nReply-To: victim1@victim.test\r\nReturn-Path: <victim2@victim.test>\r\n\
        Sender: victim3@victim.test\r\nDisposition-Notification-To: victim4@victim.test\r\n\
        Errors-To: victim5@victim.test\r\nTo: rcpt@dest.example\r\nSubject: s\r\n\r\nbody\r\n";
    let rig = failing_rig(true, false).await;
    rig.send(Mail::with_text(hostile, &[RECIPIENT])).await;
    eventually("the bounce arrives", async || !rig.remote.messages().is_empty()).await;
    let bounce = rig.remote.only_message();
    assert_eq!((bounce.sender.as_str(), bounce.recipients.as_slice()), ("", &[SENDER.to_owned()][..]));
    let text = bounce.text();
    let (headers, _) = text.split_once("\r\n\r\n").expect("headers and a body");
    assert!(headers.lines().any(|line| line.starts_with("To: ") && line.contains(SENDER)), "{headers}");
    assert!(!headers.contains("victim"), "{headers}");
}

#[tokio::test]
async fn one_bounce_reports_every_recipient_that_failed_together() {
    let rig = failing_rig(true, false).await;
    rig.remote.answer_recipients(|recipient| {
        recipient.ends_with("@dest.example").then(|| Reply::new(550, Some("5.1.1"), "no such user"))
    });
    rig.send_to(&["a@dest.example", "b@dest.example"]).await;
    eventually("the bounce arrives", async || !rig.remote.messages().is_empty()).await;
    eventually("everything is sent", async || rig.waiting().await == 0).await;
    let text = rig.remote.only_message().text();
    for recipient in ["a@dest.example", "b@dest.example"] {
        assert!(text.contains(&format!("Final-Recipient: rfc822; {recipient}")), "{text}");
    }
}

#[tokio::test]
async fn expired_mail_is_reported_with_the_status_of_an_expired_delivery() {
    let rig = Rig::prepare(RigOptions::default()).await;
    rig.route_bounces_to_the_remote();
    let lifetime = Duration::from_millis(1);
    let message_id = rig.send(Mail { lifetime, ..Mail::to(&[RECIPIENT]) }).await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    rig.start_engine();
    rig.event(message_id, MessageEventType::Expired).await;
    eventually("the bounce arrives", async || !rig.remote.messages().is_empty()).await;
    assert!(rig.remote.only_message().text().contains("Status: 4.4.7"));
}
