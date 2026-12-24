use std::time::{Duration, Instant};

use tokio::net::TcpStream;

use crate::support::{TestServer, letter};

const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(200);
const FAREWELL: &str = "* BYE The server is shutting down";

#[tokio::test]
async fn open_sessions_end_as_soon_as_they_have_nothing_to_do() {
    let server = TestServer::start();
    let address = server.address();
    let mut quiet = server.opened("INBOX").await;
    let mut waiting = server.opened("INBOX").await;
    waiting.start("IDLE").await;
    waiting.line().await;
    let mut unknown = server.connect().await;
    let started = Instant::now();
    server.server.stop(LONG).await;
    assert!(started.elapsed() < LONG / 2);
    for client in [&mut quiet, &mut waiting, &mut unknown] {
        assert_eq!(client.line().await, FAREWELL);
        client.expect_close().await;
    }

    assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn a_running_command_is_finished_first() {
    let server = TestServer::start();
    server.mailbox.add("INBOX", &letter("one"));
    let mut client = server.opened("INBOX").await;
    server.mailbox.answer_after(Duration::from_millis(300));
    let tag = client.start("FETCH 1 UID").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let stopping = tokio::spawn(server.server.stop(LONG));
    assert_eq!(client.finish(&tag).await.only(), "* 1 FETCH (UID 1)");
    assert_eq!(client.line().await, FAREWELL);
    client.expect_close().await;
    drop(client);
    stopping.await.expect("a clean stop");
}

#[tokio::test]
async fn a_command_that_never_ends_does_not_hold_up_the_stop() {
    let server = TestServer::start();
    let mut client = server.opened("INBOX").await;
    server.mailbox.answer_after(LONG * 10);
    client.start("FETCH 1:* UID").await;
    client.start("NOOP").await;
    tokio::time::sleep(Duration::from_millis(50)).await;
    let started = Instant::now();
    server.server.stop(SHORT).await;
    assert!(started.elapsed() < LONG / 2);
    let mut last = client.line().await;
    while !last.starts_with("* BYE") {
        last = client.line().await;
    }

    assert_eq!(last, FAREWELL);
}
