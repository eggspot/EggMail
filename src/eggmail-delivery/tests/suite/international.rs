use eggmail_dkim::DkimStatus;
use eggmail_dsn::InboundReport;
use eggmail_mime::{MimeLimits, MimeMessage, inspection};
use eggmail_smtp_protocol::BodyType;
use eggmail_storage::records::MessageEventType;

use crate::rig::{Mail, RECIPIENT, ReceivedMessage, RemoteOptions, Rig, RigOptions, SENDER, eventually};

const HEADERS: &str = "From: sender@example.org\r\nTo: rcpt@dest.example\r\nSubject: Hello\r\n\
    Message-ID: <t@example.org>\r\nDate: Mon, 12 Oct 2026 08:00:00 +0000\r\n";
const UTF8_HEADERS: &str = "From: Jürgen <sender@example.org>\r\nTo: rcpt@dest.example\r\nSubject: Grüße\r\n\
    Message-ID: <u@example.org>\r\nDate: Mon, 12 Oct 2026 08:00:00 +0000\r\n";
const UTF8_TEXT: &str = "Grüße aus München, a longer line that is mostly plain ASCII text.\r\nZweite Zeile\r\n";
const INTERNATIONAL_RECIPIENT: &str = "пользователь@dest.example";
const SEVEN_BIT_ONLY: RemoteOptions =
    RemoteOptions { offers_smtp_utf8: true, offers_eight_bit_mime: false, offers_start_tls: false };
const WITHOUT_SMTP_UTF8: RemoteOptions =
    RemoteOptions { offers_smtp_utf8: false, offers_eight_bit_mime: true, offers_start_tls: false };
const WITHOUT_EXTENSIONS: RemoteOptions =
    RemoteOptions { offers_smtp_utf8: false, offers_eight_bit_mime: false, offers_start_tls: false };

fn eight_bit(headers: &str) -> String {
    format!(
        "{headers}MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\
        Content-Transfer-Encoding: 8bit\r\n\r\n{UTF8_TEXT}"
    )
}

async fn start(remote: RemoteOptions) -> Rig {
    let rig = Rig::start(RigOptions { remote, ..RigOptions::default() }).await;
    rig.route_bounces_to_the_remote();
    rig
}

async fn start_with_two_hosts(second_remote: RemoteOptions) -> Rig {
    let options = RigOptions { remote: WITHOUT_SMTP_UTF8, second_remote, ..RigOptions::default() };
    let rig = Rig::start(options).await;
    rig.route_bounces_to_the_remote();
    rig.add_hosts("dual.example", &[(10, "mx1.dual.example"), (20, "mx2.dual.example")]);
    rig
}

async fn deliver(rig: &Rig, mail: Mail) -> ReceivedMessage {
    let message_id = rig.send(mail).await;
    rig.event(message_id, MessageEventType::Delivered).await;
    rig.remote.only_message()
}

async fn bounce_of(rig: &Rig) -> ReceivedMessage {
    eventually("the bounce arrives", async || !rig.remote.messages_to(SENDER).is_empty()).await;
    rig.remote.messages_to(SENDER).remove(0)
}

#[tokio::test]
async fn a_message_is_declared_as_what_it_is_and_sent_unchanged() {
    let cases = [
        (Mail::to(&[RECIPIENT]), BodyType::SevenBit, false),
        (Mail::with_text(&eight_bit(HEADERS), &[RECIPIENT]), BodyType::EightBitMime, false),
        (Mail::with_text(&eight_bit(UTF8_HEADERS), &[RECIPIENT]), BodyType::EightBitMime, true),
        (Mail::to(&[INTERNATIONAL_RECIPIENT]), BodyType::SevenBit, true),
    ];
    for (mail, body_type, smtp_utf8) in cases {
        let rig = start(RemoteOptions::default()).await;
        let (raw, recipients) = (mail.raw.clone(), mail.to.clone());
        let message = deliver(&rig, mail).await;
        assert_eq!((message.parameters.body_type, message.parameters.smtp_utf8), (body_type, smtp_utf8));
        assert_eq!(message.body, raw);
        assert_eq!(message.recipients, recipients);
    }
}

#[tokio::test]
async fn an_eight_bit_body_is_converted_for_a_server_that_takes_only_seven_bits() {
    let rig = start(SEVEN_BIT_ONLY).await;
    let message = deliver(&rig, Mail::with_text(&eight_bit(HEADERS), &[RECIPIENT])).await;
    assert_eq!(message.parameters.body_type, BodyType::SevenBit);
    assert!(!inspection::has_eight_bit_body(&message.body));
    let text = message.text();
    assert!(text.contains("Content-Transfer-Encoding: quoted-printable\r\n"), "{text}");
    assert!(text.contains("Subject: Hello\r\n"), "{text}");
    let parsed = MimeMessage::parse(&message.body);
    assert_eq!(parsed.root().decoded_body(), UTF8_TEXT.as_bytes());
}

#[tokio::test]
async fn the_signature_covers_the_bytes_that_are_sent_converted_or_not() {
    let cases = [(RemoteOptions::default(), "Grüße", "Größe"), (SEVEN_BIT_ONLY, "Gr=C3=BC", "Gr=C3=B6")];
    for (remote, sent, altered) in cases {
        let rig = start(remote).await;
        rig.publish_signing_key("example.org").await;
        let message = deliver(&rig, Mail::with_text(&eight_bit(HEADERS), &[RECIPIENT])).await;
        assert!(message.text().starts_with("DKIM-Signature:"));
        let changed = message.text().replacen(sent, altered, 1).into_bytes();
        assert_ne!(changed, message.body);
        for (body, status) in [(&message.body, DkimStatus::Pass), (&changed, DkimStatus::Fail)] {
            let signatures = rig.verified_signatures(body).await;
            assert_eq!(signatures.iter().map(|signature| signature.status).collect::<Vec<_>>(), [status]);
        }
    }
}

#[tokio::test]
async fn a_message_is_converted_and_signed_for_the_host_that_answers() {
    let rig = start(SEVEN_BIT_ONLY).await;
    rig.publish_signing_key("example.org").await;
    rig.add_hosts("dual.example", &[(5, "down.dual.example"), (10, "mx.dual.example")]);
    let message = deliver(&rig, Mail::with_text(&eight_bit(HEADERS), &["rcpt@dual.example"])).await;
    assert!(!inspection::has_eight_bit_body(&message.body));
    assert_eq!(rig.verified_signatures(&message.body).await[0].status, DkimStatus::Pass);
}

#[tokio::test]
async fn a_message_that_cannot_be_converted_bounces_with_the_reason_and_the_recipient_stays_usable() {
    let rig = start(SEVEN_BIT_ONLY).await;
    let raw = format!(
        "{HEADERS}MIME-Version: 1.0\r\nContent-Type: message/rfc822\r\n\r\nFrom: jürgen@example.org\r\n\
        Subject: Grüße\r\n\r\nGrüße\r\n"
    );
    let message_id = rig.send(Mail::with_text(&raw, &[RECIPIENT])).await;
    let bounced = rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!(bounced.enhanced_code.as_deref(), Some("5.6.1"));
    let reason = bounced.message.expect("the reason");
    assert!(reason.contains("8BITMIME") && reason.contains("header"), "{reason}");
    assert!(!rig.is_suppressed(RECIPIENT).await);
    assert!(bounce_of(&rig).await.text().contains("Status: 5.6.1"));
    assert!(rig.remote.messages_to(RECIPIENT).is_empty());
}

#[tokio::test]
async fn utf8_headers_are_never_sent_to_a_server_that_does_not_take_them() {
    let flagged = Mail { has_utf8_headers: true, ..Mail::to(&[RECIPIENT]) };
    for mail in [Mail::with_text(&eight_bit(UTF8_HEADERS), &[RECIPIENT]), flagged] {
        let rig = start(WITHOUT_SMTP_UTF8).await;
        let message_id = rig.send(mail).await;
        let bounced = rig.event(message_id, MessageEventType::Bounced).await;
        assert_eq!(bounced.enhanced_code.as_deref(), Some("5.6.9"));
        assert!(bounced.message.expect("the reason").contains("SMTPUTF8"));
        bounce_of(&rig).await;
        assert!(rig.remote.messages_to(RECIPIENT).is_empty());
    }
}

#[tokio::test]
async fn a_message_the_first_mail_host_cannot_take_goes_to_the_next_one_that_can() {
    let rig = start_with_two_hosts(RemoteOptions::default()).await;
    let message_id = rig.send(Mail::with_text(&eight_bit(UTF8_HEADERS), &["rcpt@dual.example"])).await;
    let delivered = rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(delivered.mx_host.as_deref(), Some("mx2.dual.example"));
    assert!(rig.remote.messages().is_empty());
    assert!(rig.second_remote.only_message().parameters.smtp_utf8);
    assert!(!rig.has_event(message_id, MessageEventType::Bounced).await);
}

#[tokio::test]
async fn only_the_recipients_the_first_mail_host_cannot_take_are_offered_to_the_next_one() {
    let (plain, international) = ("plain@dual.example", "пользователь@dual.example");
    let rig = start_with_two_hosts(RemoteOptions::default()).await;
    let message_id = rig.send_to(&[plain, international]).await;
    let delivered = rig.wait_for(message_id, MessageEventType::Delivered, 2).await;
    assert!(!rig.has_event(message_id, MessageEventType::Bounced).await);
    let expected = [
        (plain, "mx1.dual.example", rig.remote.only_message(), false),
        (international, "mx2.dual.example", rig.second_remote.only_message(), true),
    ];
    for (recipient, mx_host, message, smtp_utf8) in expected {
        assert_eq!(message.recipients, [recipient]);
        assert_eq!(message.parameters.smtp_utf8, smtp_utf8);
        let event = delivered.iter().find(|event| event.recipient.as_deref() == Some(recipient));
        assert_eq!(event.expect("a delivery").mx_host.as_deref(), Some(mx_host));
    }
}

#[tokio::test]
async fn a_recipient_that_no_mail_host_can_take_fails_while_the_others_are_delivered() {
    let rig = start_with_two_hosts(WITHOUT_SMTP_UTF8).await;
    let message_id = rig.send_to(&["plain@dual.example", "пользователь@dual.example"]).await;
    let bounced = rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!(bounced.enhanced_code.as_deref(), Some("5.6.7"));
    let delivered = rig.event(message_id, MessageEventType::Delivered).await;
    assert_eq!(delivered.recipient.as_deref(), Some("plain@dual.example"));
}

#[tokio::test]
async fn a_refusal_is_final_only_when_every_mail_host_was_asked() {
    for max_mx_hosts_per_attempt in [1, 5] {
        let mut options =
            RigOptions { remote: WITHOUT_SMTP_UTF8, second_remote: WITHOUT_SMTP_UTF8, ..RigOptions::default() };
        options.delivery.max_mx_hosts_per_attempt = max_mx_hosts_per_attempt;
        let rig = Rig::start(options).await;
        rig.route_bounces_to_the_remote();
        rig.add_hosts("dual.example", &[(10, "mx1.dual.example"), (20, "mx2.dual.example")]);
        let message_id = rig.send(Mail::with_text(&eight_bit(UTF8_HEADERS), &["rcpt@dual.example"])).await;
        if max_mx_hosts_per_attempt == 1 {
            let deferred = rig.event(message_id, MessageEventType::Deferred).await;
            assert!(deferred.message.expect("the reason").contains("other mail hosts were not asked"));
            assert!(!rig.has_event(message_id, MessageEventType::Bounced).await);
        } else {
            let bounced = rig.event(message_id, MessageEventType::Bounced).await;
            assert_eq!(bounced.enhanced_code.as_deref(), Some("5.6.9"));
        }

        assert!(rig.remote.messages_to("rcpt@dual.example").is_empty());
        assert!(rig.second_remote.messages().is_empty());
    }
}

#[tokio::test]
async fn a_refusal_is_not_final_while_another_mail_host_is_unreachable() {
    for (refusing, unreachable) in [(10, 20), (20, 10)] {
        let rig = start(WITHOUT_SMTP_UTF8).await;
        let hosts = [(refusing, "mx1.flaky.example"), (unreachable, "down.flaky.example")];
        rig.add_hosts("flaky.example", &hosts);
        let message_id = rig.send(Mail::with_text(&eight_bit(UTF8_HEADERS), &["rcpt@flaky.example"])).await;
        rig.event(message_id, MessageEventType::Deferred).await;
        assert!(!rig.has_event(message_id, MessageEventType::Bounced).await);
        assert!(rig.remote.messages().is_empty());
    }
}

#[tokio::test]
async fn an_international_recipient_that_fails_gets_a_report_the_mail_host_of_the_sender_can_take() {
    let cases = [(WITHOUT_SMTP_UTF8, BodyType::EightBitMime), (WITHOUT_EXTENSIONS, BodyType::SevenBit)];
    for (remote, body_type) in cases {
        let rig = start(remote).await;
        let message_id = rig.send_to(&["plain@dest.example", INTERNATIONAL_RECIPIENT]).await;
        let bounced = rig.event(message_id, MessageEventType::Bounced).await;
        assert_eq!(bounced.recipient.as_deref(), Some(INTERNATIONAL_RECIPIENT));
        assert_eq!(bounced.enhanced_code.as_deref(), Some("5.6.7"));
        assert!(!rig.is_suppressed(INTERNATIONAL_RECIPIENT).await);
        rig.event(message_id, MessageEventType::Delivered).await;
        let delivered = &rig.remote.messages_to("plain@dest.example")[0];
        assert_eq!(delivered.recipients, ["plain@dest.example"]);
        assert!(!delivered.parameters.smtp_utf8);

        let bounce = bounce_of(&rig).await;
        assert_eq!((bounce.sender.as_str(), bounce.parameters.body_type), ("", body_type));
        let is_eight_bit = body_type == BodyType::EightBitMime;
        assert_eq!(inspection::has_eight_bit_body(&bounce.body), is_eight_bit);
        let parsed = MimeMessage::parse(&bounce.body);
        let content_type = parsed.root().children()[1].content_type();
        assert_eq!((content_type.media_type(), content_type.subtype()), ("message", "global-delivery-status"));

        let report = InboundReport::parse(&bounce.body, &MimeLimits::default());
        let recipients = &report.delivery_status().expect("a delivery status").recipients;
        assert_eq!(recipients.len(), 1);
        assert_eq!(recipients[0].final_recipient.as_deref(), Some(INTERNATIONAL_RECIPIENT));
        assert_eq!(recipients[0].status.as_deref(), Some("5.6.7"));
        assert!(recipients[0].is_permanent_failure());
    }
}

#[tokio::test]
async fn an_international_sender_needs_the_extension_unless_a_bounce_address_takes_its_place() {
    let from = || Mail { from: "пользователь@example.org".to_owned(), ..Mail::to(&[RECIPIENT]) };
    let rig = start(WITHOUT_SMTP_UTF8).await;
    let message_id = rig.send(from()).await;
    let bounced = rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!(bounced.enhanced_code.as_deref(), Some("5.6.7"));

    let (options, _) = RigOptions::with_bounce_domain("bounces.egg.test");
    let rig = Rig::start(RigOptions { remote: WITHOUT_SMTP_UTF8, ..options }).await;
    let message = deliver(&rig, from()).await;
    assert!(message.sender.ends_with("@bounces.egg.test"), "{}", message.sender);
    assert!(!message.parameters.smtp_utf8);
}

#[tokio::test]
async fn international_domains_travel_in_their_ascii_form_and_need_no_extension() {
    let (options, _) = RigOptions::with_bounce_domain("bounces.пример.test");
    let rig = Rig::start(RigOptions { remote: WITHOUT_SMTP_UTF8, ..options }).await;
    rig.add_hosts("xn--e1afmkfd.example", &[(10, "mx.dest.example")]);
    let message = deliver(&rig, Mail::to(&["user@пример.example"])).await;
    assert_eq!(message.recipients, ["user@xn--e1afmkfd.example"]);
    assert!(message.sender.ends_with("@bounces.xn--e1afmkfd.test"), "{}", message.sender);
    assert!(!message.parameters.smtp_utf8);
}
