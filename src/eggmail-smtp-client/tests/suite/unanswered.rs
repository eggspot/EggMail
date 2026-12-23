use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use eggmail_smtp_client::{ClientError, ClientErrorKind, ClientOptions, Outcome, SendReport, SmtpConnection, Stage};
use eggmail_testkit::ScriptedServer;
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};

use crate::support::{Receiver, connect, connected, envelope_to, message, options, plain};

async fn send(connection: &mut SmtpConnection) -> Result<SendReport, ClientError> {
    connection.send(&envelope_to(&["r@dest.example"]), message("Hello\r\n").as_bytes()).await
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Point {
    Sender,
    Recipient,
    Data,
    EndOfData,
}

async fn server_that_ends_at(point: Point, last_words: &'static str) -> ScriptedServer {
    ScriptedServer::start(move |mut peer| async move {
        peer.send("220 x ESMTP\r\n").await?;
        peer.answer("250 x\r\n").await?;
        for next in [Point::Sender, Point::Recipient, Point::Data] {
            peer.read_line().await?;
            if next == point {
                return peer.send(last_words).await;
            }

            peer.send(if next == Point::Data { "354 go\r\n" } else { "250 ok\r\n" }).await?;
        }

        peer.read_data().await?;
        peer.send(last_words).await
    })
    .await
}

#[tokio::test]
async fn a_connection_lost_after_the_end_of_data_may_have_delivered_the_message() {
    for (point, stage) in [
        (Point::Sender, Stage::Sender),
        (Point::Recipient, Stage::Recipient),
        (Point::Data, Stage::Data),
        (Point::EndOfData, Stage::EndOfData),
    ] {
        let server = server_that_ends_at(point, "").await;
        let mut connection = connected(plain(server.address)).await;
        let error = send(&mut connection).await.expect_err("the server is gone");
        assert_eq!(error.stage, stage);
        assert!(matches!(error.kind, ClientErrorKind::ClosedByServer | ClientErrorKind::Broken(_)), "{error}");
        assert_eq!(connection.end_of_data_started(), point == Point::EndOfData);
        assert!(!connection.is_reusable());
    }
}

const CLOSING: &str = "421 4.7.28 Unusual rate of mail from your address, closing\r\n";

fn closing_reply(outcome: &Outcome) -> Option<&str> {
    match outcome {
        Outcome::SenderRefused(reply) | Outcome::DataRefused(reply) if reply.code() == 421 => reply.lines().next(),
        _ => None,
    }
}

#[tokio::test]
async fn a_server_that_closes_the_channel_is_quoted_and_left() {
    for point in [Point::Sender, Point::Recipient, Point::Data] {
        let one_by_one = server_that_ends_at(point, CLOSING).await;
        let pipelined = ScriptedServer::start(move |mut peer| async move {
            peer.send("220 x ESMTP\r\n").await?;
            peer.answer("250-x\r\n250 PIPELINING\r\n").await?;
            for _ in 0..3 {
                peer.read_line().await?;
            }

            let accepted_count = [Point::Sender, Point::Recipient, Point::Data].iter().position(|next| *next == point);
            let accepted = "250 ok\r\n".repeat(accepted_count.unwrap_or(0));
            peer.send(&format!("{accepted}{CLOSING}")).await
        })
        .await;
        for server in [one_by_one, pipelined] {
            let mut connection = connected(plain(server.address)).await;
            let report = send(&mut connection).await.expect("a report");
            let quoted = closing_reply(&report.outcome).unwrap_or_else(|| panic!("{point:?}: {report:?}"));
            assert!(quoted.contains("Unusual rate"));
            assert!(!connection.is_reusable() && !connection.end_of_data_started());
        }
    }
}

#[tokio::test]
async fn a_server_that_opens_data_without_a_recipient_is_left() {
    let server = ScriptedServer::start(|mut peer| async move {
        peer.send("220 x ESMTP\r\n").await?;
        peer.answer("250-x\r\n250 PIPELINING\r\n").await?;
        for _ in 0..3 {
            peer.read_line().await?;
        }

        peer.send("250 ok\r\n550 no such user\r\n354 go\r\n").await?;
        peer.wait_for_close().await
    })
    .await;
    let mut connection = connected(plain(server.address)).await;
    let report = send(&mut connection).await.expect("a report");
    assert_eq!(report.outcome, Outcome::NoRecipientAccepted);
    assert!(!connection.is_reusable());
}

#[tokio::test]
async fn a_reply_nobody_asked_for_makes_the_connection_unusable() {
    let server = server_that_ends_at(Point::EndOfData, "250 queued\r\n250 and another\r\n").await;
    let mut connection = connected(plain(server.address)).await;
    assert!(send(&mut connection).await.expect("a report").is_delivered());
    assert!(!connection.is_reusable());
}

async fn abandon_when(reached: &Notify, sending: impl Future) {
    tokio::select! {
        _ = sending => panic!("the server never answers"),
        () = async {
            timeout(Duration::from_secs(20), reached.notified()).await.expect("the server gets this far");
        } => {}
    }
}

#[tokio::test]
async fn an_abandoned_message_is_uncertain_only_after_its_end_was_sent() {
    for prefers_chunking in [false, true] {
        for is_silent_at_recipient in [true, false] {
            let reached = Arc::new(Notify::new());
            let notified = Arc::clone(&reached);
            let server = ScriptedServer::start(move |mut peer| {
                let notified = Arc::clone(&notified);
                async move {
                    peer.send("220 x ESMTP\r\n").await?;
                    peer.answer("250-x\r\n250 CHUNKING\r\n").await?;
                    peer.answer("250 ok\r\n").await?;
                    peer.read_line().await?;
                    if !is_silent_at_recipient {
                        peer.send("250 ok\r\n").await?;
                        let line = peer.read_line().await?;
                        if let Some(size) = line.strip_prefix("BDAT ").and_then(|line| line.strip_suffix(" LAST")) {
                            peer.read_bytes(size.parse().expect("a chunk size")).await?;
                        } else {
                            peer.send("354 go\r\n").await?;
                            peer.read_data().await?;
                        }
                    }

                    notified.notify_one();
                    peer.stay_silent().await
                }
            })
            .await;
            let options = ClientOptions { prefers_chunking, ..options() };
            let mut connection = connect(plain(server.address), options).await.expect("a connection");
            abandon_when(&reached, send(&mut connection)).await;
            assert_eq!(connection.end_of_data_started(), !is_silent_at_recipient);
            assert!(!connection.is_reusable());
            timeout(Duration::from_secs(2), connection.quit()).await.expect("no wait for a reply that never comes");
        }
    }
}

#[tokio::test]
async fn a_server_that_answers_every_command_slowly_cannot_hold_a_message_for_ever() {
    const PAUSE: Duration = Duration::from_millis(400);
    let server = ScriptedServer::start(|mut peer| async move {
        peer.send("220 x ESMTP\r\n").await?;
        peer.answer("250 x\r\n").await?;
        loop {
            peer.read_line().await?;
            sleep(PAUSE).await;
            peer.send("250 ok\r\n").await?;
        }
    })
    .await;
    let options = ClientOptions { transaction_timeout: Duration::from_secs(1), ..options() };
    let mut connection = connect(plain(server.address), options).await.expect("a connection");
    let envelope = envelope_to(&["r@dest.example"; 100]);
    let sent = timeout(Duration::from_secs(20), connection.send(&envelope, message("Hello\r\n").as_bytes())).await;
    let error = sent.expect("an end before the last recipient").expect_err("the time is over");
    assert!(matches!(error.kind, ClientErrorKind::TimedOut), "{error}");
    assert!(!connection.is_reusable() && !connection.end_of_data_started());
}

#[tokio::test]
async fn each_message_starts_without_an_end_of_data() {
    let receiver = Receiver::start();
    let mut connection = connected(receiver.plain_target()).await;
    assert!(!connection.end_of_data_started());
    assert!(send(&mut connection).await.expect("a report").is_delivered());
    assert!(connection.end_of_data_started());
    let refused = connection.send(&envelope_to(&["bad@dest.example"]), message("Hello\r\n").as_bytes()).await;
    assert_eq!(refused.expect("a report").outcome, Outcome::NoRecipientAccepted);
    assert!(!connection.end_of_data_started());
}
