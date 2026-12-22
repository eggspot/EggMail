use std::sync::{Arc, Mutex};

use eggmail_core::EmailAddress;
use eggmail_smtp_client::{ClientOptions, Envelope, LocalFailure, Outcome, RecipientReply};
use eggmail_smtp_protocol::{BodyType, Reply};
use eggmail_testkit::ScriptedServer;

use crate::support::{Receiver, address, connect, connected, envelope_to, message, options, plain};

#[tokio::test]
async fn refused_recipients_do_not_stop_the_others() {
    let receiver = Receiver::start();
    let mut connection = connected(receiver.plain_target()).await;
    let envelope = envelope_to(&["good@dest.example", "bad@dest.example", "good2@dest.example"]);
    let report = connection.send(&envelope, message("Hello\r\n").as_bytes()).await.expect("a report");
    assert!(report.is_delivered());
    let accepted: Vec<bool> = report.recipients.iter().map(RecipientReply::is_accepted).collect();
    assert_eq!(accepted, [true, false, true]);
    assert_eq!(report.recipients[1].reply.code(), 550);
    assert_eq!(receiver.only_message().recipients, ["good@dest.example", "good2@dest.example"]);
}

#[tokio::test]
async fn a_message_without_an_accepted_recipient_is_not_sent_and_the_next_one_is() {
    for uses_pipelining in [true, false] {
        for prefers_chunking in [true, false] {
            let receiver = Receiver::start();
            let options = ClientOptions { uses_pipelining, prefers_chunking, ..options() };
            let mut connection = connect(receiver.plain_target(), options).await.expect("a connection");
            let refused = envelope_to(&["bad1@dest.example", "bad2@dest.example"]);
            let report = connection.send(&refused, message("Hello\r\n").as_bytes()).await.expect("a report");
            assert_eq!(report.outcome, Outcome::NoRecipientAccepted);
            assert_eq!(report.recipients.len(), 2);
            assert!(receiver.messages().is_empty() && connection.is_reusable());
            assert_eq!(connection.message_count(), 0);
            let accepted = envelope_to(&["ok@dest.example"]);
            let report = connection.send(&accepted, message("Hello\r\n").as_bytes()).await.expect("a report");
            assert!(report.is_delivered());
            assert_eq!(connection.message_count(), 1);
        }
    }
}

#[tokio::test]
async fn the_final_reply_is_reported_whatever_it_says() {
    let receiver = Receiver::start();
    let mut connection = connected(receiver.plain_target()).await;
    for (code, is_reusable) in [(250, true), (554, true), (451, true), (421, false)] {
        receiver.answer_messages_with(Reply::new(code, None, "verdict"));
        let report = connection
            .send(&envelope_to(&["r@dest.example"]), message("Hello\r\n").as_bytes())
            .await
            .expect("a report");
        assert!(matches!(&report.outcome, Outcome::Answered(reply) if reply.code() == code), "{report:?}");
        assert_eq!(report.is_delivered(), code == 250);
        assert_eq!(connection.is_reusable(), is_reusable, "{code}");
    }
}

#[tokio::test]
async fn the_envelope_arrives_with_its_parameters() {
    for uses_pipelining in [true, false] {
        let receiver = Receiver::start();
        let options = ClientOptions { uses_pipelining, ..options() };
        let mut connection = connect(receiver.plain_target(), options).await.expect("a connection");
        let text = message("Grüße\r\n");
        let international = Envelope {
            sender: address("Jürgen.Sender+tag@Example.ORG"),
            recipients: vec![address("réci@dést.example")],
            needs_smtp_utf8: true,
            has_eight_bit_content: true,
        };
        let bounce = Envelope {
            sender: EmailAddress::null(),
            ..envelope_to(&["a@dest.example", "b@dest.example"])
        };
        for envelope in [&international, &bounce] {
            assert!(connection.send(envelope, text.as_bytes()).await.expect("a report").is_delivered());
        }

        let messages = receiver.messages();
        assert_eq!(messages[0].sender, "Jürgen.Sender+tag@example.org");
        assert_eq!(messages[0].recipients, ["réci@xn--dst-bma.example"]);
        assert_eq!(messages[0].parameters.size, Some(text.len() as u64));
        assert_eq!(messages[0].parameters.body_type, BodyType::EightBitMime);
        assert!(messages[0].parameters.smtp_utf8);
        assert_eq!(messages[0].body, text);
        assert_eq!(messages[1].sender, "");
        assert_eq!(messages[1].recipients, ["a@dest.example", "b@dest.example"]);
        assert_eq!(messages[1].parameters.body_type, BodyType::SevenBit);
        assert!(!messages[1].parameters.smtp_utf8);
    }
}

#[tokio::test]
async fn the_longest_addresses_are_written_whole() {
    let longest = format!("{}@{d}.{d}.{d}.example", "l".repeat(64), d = "d".repeat(60));
    let receiver = Receiver::start();
    let mut connection = connected(receiver.plain_target()).await;
    let envelope = Envelope { sender: address(&longest), ..envelope_to(&[longest.as_str()]) };
    let report = connection.send(&envelope, message("Hello\r\n").as_bytes()).await.expect("a report");
    assert!(report.is_delivered());
    let received = receiver.only_message();
    assert_eq!(received.sender, longest);
    assert_eq!(received.recipients, [longest]);
}

#[tokio::test]
async fn a_message_the_server_cannot_take_never_leaves() {
    let receiver = Receiver::with_options(|options| {
        options.max_message_size = 1000;
        options.offers_smtp_utf8 = false;
        options.offers_eight_bit_mime = false;
    });
    let mut connection = connected(receiver.plain_target()).await;
    let large = message(&format!("{}\r\n", "x".repeat(5000)));
    let small = message("Hello\r\n");
    let envelope = envelope_to(&["r@dest.example"]);
    let international = Envelope { needs_smtp_utf8: true, ..envelope.clone() };
    let eight_bit = Envelope { has_eight_bit_content: true, ..envelope.clone() };
    for (envelope, text, failure) in [
        (&envelope, &large, LocalFailure::MessageTooLarge),
        (&international, &small, LocalFailure::SmtpUtf8NotOffered),
        (&eight_bit, &small, LocalFailure::EightBitNotOffered),
    ] {
        let report = connection.send(envelope, text.as_bytes()).await.expect("a report");
        assert_eq!(report.outcome, Outcome::NotSent(failure));
    }

    assert!(receiver.messages().is_empty());
    assert!(connection.send(&envelope, small.as_bytes()).await.expect("a report").is_delivered());
}

async fn recipient_lines(extension: &'static str, recipients: &[&str]) -> Vec<String> {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&lines);
    let recipient_count = recipients.len();
    let peer = ScriptedServer::start(move |mut peer| {
        let recorded = Arc::clone(&recorded);
        async move {
            peer.send("220 x ESMTP\r\n").await?;
            peer.answer(&format!("250-x\r\n250 {extension}\r\n")).await?;
            peer.answer("250 ok\r\n").await?;
            for _ in 0..recipient_count {
                let line = peer.answer("250 ok\r\n").await?;
                recorded.lock().expect("the recorded lines").push(line);
            }

            peer.answer("354 go\r\n").await?;
            peer.read_data().await?;
            peer.send("250 queued\r\n").await?;
            peer.wait_for_close().await
        }
    })
    .await;
    let mut connection = connected(plain(peer.address)).await;
    let report = connection.send(&envelope_to(recipients), message("hi\r\n").as_bytes()).await.expect("a report");
    assert!(report.is_delivered());
    let recorded = lines.lock().expect("the recorded lines").clone();
    recorded
}

#[tokio::test]
async fn the_original_recipient_is_declared_to_a_server_that_reports_deliveries() {
    let lines = recipient_lines("DSN", &["alice@dest.example", "o'brien+tag=x@dest.example"]).await;
    assert_eq!(
        lines,
        [
            "RCPT TO:<alice@dest.example> ORCPT=rfc822;alice@dest.example",
            "RCPT TO:<o'brien+tag=x@dest.example> ORCPT=rfc822;o'brien+2Btag+3Dx@dest.example",
        ]
    );
    assert_eq!(recipient_lines("SIZE 1000", &["alice@dest.example"]).await, ["RCPT TO:<alice@dest.example>"]);
}
