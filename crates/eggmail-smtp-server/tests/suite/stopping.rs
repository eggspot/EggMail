use std::time::Duration;

use tokio::net::TcpStream;
use tokio::time::timeout;

use crate::support::{Behaviour, TestServer, count, eventually};

const LONG: Duration = Duration::from_secs(60);
const SHORT: Duration = Duration::from_millis(200);

#[tokio::test]
async fn an_idle_session_is_told_that_the_server_stops() {
    let server = TestServer::start();
    let address = server.server.address_of("open").expect("the open listener");
    let mut idle = server.greeted("open").await;
    let mut between_chunks = server.greeted("open").await;
    between_chunks.begin_message("a@b.example", &["c@d.example"]).await;
    between_chunks.send("BDAT 5\r\nhello").await;
    between_chunks.expect(250).await;
    server.server.stop(SHORT).await;
    for client in [&mut idle, &mut between_chunks] {
        assert_eq!(client.expect(421).await.enhanced_code(), Some("4.3.2"));
        client.expect_close().await;
    }

    assert_eq!(server.records.refusals(), [421]);
    assert_eq!(count(&server.records.ended_sessions), 2);
    assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn a_message_on_its_way_is_still_accepted() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    let records = server.records;
    let stopping = tokio::spawn(server.server.stop(LONG));
    client.send("Subject: last\r\n\r\nbody\r\n.\r\n").await;
    client.expect(250).await;
    client.command("MAIL FROM:<a@b.example>", 421).await;
    client.expect_close().await;
    drop(client);
    timeout(LONG / 2, stopping).await.expect("no wait without sessions").expect("a clean stop");
    assert_eq!(records.bodies(), ["Subject: last\r\n\r\nbody\r\n"]);
}

#[tokio::test]
async fn a_handler_that_never_answers_does_not_hold_up_the_stop() {
    let server =
        TestServer::with_behaviour(Behaviour { never_finishes_a_message: true, ..Behaviour::default() });
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    client.send("Subject: stuck\r\n\r\nbody\r\n.\r\n").await;
    let memory = server.server.memory();
    eventually("the message is with the handler", || memory.used() > 0).await;
    timeout(LONG, server.server.stop(SHORT)).await.expect("the stop ends");
    client.expect(421).await;
    client.expect_close().await;
    assert_eq!(count(&server.records.ended_sessions), 1);
}
