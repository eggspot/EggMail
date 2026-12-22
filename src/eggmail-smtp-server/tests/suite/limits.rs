use std::sync::Arc;
use std::time::Duration;

use eggmail_core::SystemClock;
use eggmail_testkit::{ManualClock, RawSmtpClient};
use time::macros::datetime;

use crate::support::{Behaviour, TestServer, eventually};

async fn assert_admitted_again(server: &TestServer) {
    for _ in 0..200 {
        if server.connect("open").await.read_reply().await.is_some_and(|reply| reply.code() == 220) {
            return;
        }

        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    panic!("the place of the closed connection was not given back");
}

#[tokio::test]
async fn connections_over_a_limit_are_refused_until_one_closes() {
    let servers = [
        TestServer::with_options(|options| options.max_connections = 2),
        TestServer::with_options(|options| options.max_connections_per_network = 2),
        TestServer::with_options(|options| options.listeners[0].max_connections = Some(2)),
    ];
    for server in servers {
        let first = server.greeted("open").await;
        let _second = server.greeted("open").await;
        assert_eq!(server.connect("open").await.expect(421).await.enhanced_code(), Some("4.7.0"));
        drop(first);
        assert_admitted_again(&server).await;
    }
}

#[tokio::test]
async fn the_limit_of_one_listener_leaves_the_others_open() {
    let server = TestServer::with_options(|options| options.listeners[0].max_connections = Some(1));
    let _only = server.greeted("open").await;
    server.connect("open").await.expect(421).await;
    server.connect("submission").await.expect(220).await;
}

#[tokio::test]
async fn a_session_has_a_maximum_number_of_messages() {
    let server = TestServer::with_options(|options| options.max_messages_per_session = 2);
    let mut client = server.greeted("open").await;
    for _ in 0..2 {
        assert_eq!(client.send_message("Subject: x\r\n\r\nx\r\n").await.code(), 250);
    }

    client.command("MAIL FROM:<a@b.example>", 421).await;
    client.expect_close().await;
}

#[tokio::test]
async fn a_message_that_arrives_too_slowly_is_cut_off() {
    let server = TestServer::with_options(|options| {
        options.max_data_duration = Duration::from_millis(600);
        options.data_timeout = Duration::from_secs(20);
    });
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    let mut reply = None;
    for _ in 0..100 {
        if reply.is_some() || client.try_send(b"X: y\r\n").await.is_err() {
            break;
        }

        reply = client.read_reply_within(Duration::from_millis(100)).await;
    }

    assert_eq!(reply.map(|reply| reply.code()), Some(421));
    assert!(server.records.messages().is_empty());
}

#[tokio::test]
async fn a_session_ends_at_its_maximum_age_whatever_the_client_keeps_sending() {
    for (setup, keep_alive) in [("NOOP", "NOOP"), ("BDAT 0", "BDAT 0")] {
        let clock = Arc::new(ManualClock::starting_at(datetime!(2026-10-12 12:00 UTC)));
        let server = TestServer::with(Behaviour::default(), clock.clone(), |options| {
            options.listeners[0].max_session_duration = Some(Duration::from_secs(60));
        });
        let mut client = server.greeted("open").await;
        client.begin_message("a@sender.test", &["b@example.org"]).await;
        client.command(setup, 250).await;
        clock.advance(Duration::from_secs(120));
        client.command(keep_alive, 250).await;
        assert_eq!(client.expect(421).await.enhanced_code(), Some("4.4.2"));
        client.expect_close().await;
        let expected: &[u16] = if keep_alive == "NOOP" { &[] } else { &[421] };
        assert_eq!(server.records.refusals(), expected);
    }
}

async fn hold_a_partial_message(client: &mut RawSmtpClient, length: usize) {
    client.begin_data().await;
    client.send(&format!("Subject: s\r\n\r\n{}", "x".repeat(length))).await;
}

#[tokio::test]
async fn a_sender_that_holds_the_memory_makes_others_wait_and_everything_is_given_back() {
    let servers = [
        TestServer::with_options(|options| options.max_memory = 55_000),
        TestServer::with_options(|options| options.listeners[0].max_memory = Some(55_000)),
        TestServer::with_options(|options| options.listeners[0].max_memory_per_network = Some(55_000)),
    ];
    let large_body = format!("Subject: s\r\n\r\n{}\r\n", "x".repeat(30_000));
    for server in servers {
        let mut holder = server.greeted("open").await;
        let mut other = server.greeted("open").await;
        hold_a_partial_message(&mut holder, 30_000).await;
        let memory = server.server.memory();
        eventually("the partial message is counted", || memory.used() >= 30_000).await;
        assert_eq!(other.send_message(&large_body).await.code(), 452);
        holder.send("\r\n.\r\n").await;
        holder.expect(250).await;
        assert_eq!(memory.used(), 0);
        assert_eq!(other.send_message(&large_body).await.code(), 250);
        assert_eq!(server.records.refusals(), [452]);
    }
}

#[tokio::test]
async fn a_message_that_finds_no_memory_at_all_is_deferred() {
    let server = TestServer::with_options(|options| options.max_memory = 1024);
    let mut client = server.greeted("open").await;
    for _ in 0..3 {
        assert_eq!(client.send_message("Subject: s\r\n\r\nbody\r\n").await.code(), 452);
        assert_eq!(server.server.memory().used(), 0);
    }
}

#[tokio::test]
async fn memory_reserved_by_the_handler_counts_until_it_lets_go() {
    let behaviour = Behaviour { bytes_reserved_per_recipient: Some(600), ..Behaviour::default() };
    let server = TestServer::with(behaviour, Arc::new(SystemClock), |options| {
        options.listeners[0].max_memory = Some(1000);
    });
    let mut client = server.greeted("open").await;
    client.begin_message("a@sender.test", &["b@example.org", "c@example.org"]).await;
    client.command("RSET", 250).await;
    client.begin_message("a@sender.test", &["b@example.org"]).await;
    assert_eq!(server.records.reservations(), [true, false, true]);
    drop(client);
    let memory = server.server.memory();
    eventually("the memory is given back", || memory.used() == 0).await;
}
