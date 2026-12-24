use eggmail_dkim::DkimStatus;
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{MessageEventType, MessageSource};

use crate::rig::{Mail, RECIPIENT, RemoteOptions, Rig, RigOptions, SENDER, eventually};

const REWRITTEN_SENDER: &str = "SRS0=abcdefgh=aa=other.test=alice@example.org";
const HEADERS: &str = "Received: by relay\r\nFrom: Alice <alice@other.test>\r\nTo: bob@dest.example\r\n\
    Subject: Hello\r\nMessage-ID: <orig@other.test>\r\nDate: Mon, 12 Oct 2026 08:00:00 +0000\r\n";
const EIGHT_BIT_REST: &str = "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\
    Content-Transfer-Encoding: 8bit\r\n\r\nGrüße aus München\r\n";

async fn start(remote: RemoteOptions) -> Rig {
    let (mut options, _) = RigOptions::with_bounce_domain("bounces.egg.test");
    options.delivery.reports_bounces_of_api_submissions = true;
    options.remote = remote;
    Rig::start(options).await
}

fn forward(raw: &str) -> Mail {
    let from = REWRITTEN_SENDER.to_owned();
    Mail { from, source: MessageSource::Forward, ..Mail::with_text(raw, &[RECIPIENT]) }
}

#[tokio::test]
async fn a_forward_keeps_its_rewritten_or_null_sender_while_other_mail_gets_a_bounce_address() {
    let rig = start(RemoteOptions::default()).await;
    let raw = format!("{HEADERS}\r\nbody\r\n");
    for sender in [REWRITTEN_SENDER, ""] {
        let sent_before = rig.remote.messages().len();
        let message_id = rig.send(Mail { from: sender.to_owned(), ..forward(&raw) }).await;
        rig.event(message_id, MessageEventType::Delivered).await;
        assert_eq!(rig.remote.messages()[sent_before].sender, sender);
    }

    let api = Mail { source: MessageSource::Api, ..Mail::with_text(&raw, &["rcpt2@dest.example"]) };
    let message_id = rig.send(api).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    let sender = &rig.remote.messages_to("rcpt2@dest.example")[0].sender;
    assert!(sender.ends_with("@bounces.egg.test"), "{sender}");
}

#[tokio::test]
async fn a_forward_is_never_converted_for_a_server_that_takes_only_seven_bits() {
    let rig = start(RemoteOptions { offers_eight_bit_mime: false, ..RemoteOptions::default() }).await;
    let raw = format!("{HEADERS}{EIGHT_BIT_REST}");
    let message_id = rig.send(forward(&raw)).await;
    let bounced = rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!(bounced.enhanced_code.as_deref(), Some("5.6.1"));
    assert!(rig.remote.messages().is_empty());

    let message_id = rig.send(Mail::with_text(&raw, &["rcpt2@dest.example"])).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(rig.remote.messages().len(), 1);
}

#[tokio::test]
async fn a_forward_arrives_byte_for_byte() {
    let rig = start(RemoteOptions::default()).await;
    let raw = format!("{HEADERS}{EIGHT_BIT_REST}{}\r\n", "x".repeat(900));
    let message_id = rig.send(forward(&raw)).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(rig.remote.only_message().text(), raw);
}

#[tokio::test]
async fn a_forward_is_signed_by_the_domain_of_its_route_and_the_original_signature_stays_as_it_was() {
    let rig = start(RemoteOptions::default()).await;
    rig.publish_signing_key("example.org").await;
    let original = "DKIM-Signature: v=1; a=rsa-sha256; c=relaxed/relaxed; d=other.test; s=sel; h=from:to:subject; \
        bh=AAAA; b=BBBB\r\n";
    let raw = format!("{original}{HEADERS}\r\nbody\r\n");
    let message_id = rig.send(forward(&raw)).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    let message = rig.remote.only_message();
    let text = message.text();
    let added = text.strip_suffix(&raw).expect("the original message is unchanged");
    assert!(added.starts_with("DKIM-Signature:") && added.contains("d=example.org"), "{added}");
    assert_eq!(added.matches("DKIM-Signature:").count(), 1);
    assert!(!added.contains("other.test"), "{added}");
    let signatures = rig.verified_signatures(&message.body).await;
    let ours = signatures.iter().find(|signature| signature.domain.as_deref() == Some("example.org"));
    assert_eq!(ours.expect("our signature").status, DkimStatus::Pass);
}

#[tokio::test]
async fn a_forward_that_fails_produces_no_bounce() {
    let rig = start(RemoteOptions::default()).await;
    rig.route_bounces_to_the_remote();
    rig.dns.mx("other.test", 10, "mx.example.org");
    rig.remote.answer_recipients(|recipient| {
        (recipient == RECIPIENT).then(|| Reply::new(550, Some("5.1.1"), "no such user"))
    });
    let message_id = rig.send(forward(&format!("{HEADERS}\r\nbody\r\n"))).await;
    rig.event(message_id, MessageEventType::Bounced).await;
    eventually("the queue is empty", async || rig.waiting().await == 0).await;
    assert!(rig.remote.messages_to(SENDER).is_empty());
    assert!(rig.remote.messages().is_empty());
}
