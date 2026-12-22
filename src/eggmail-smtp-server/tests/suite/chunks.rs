use eggmail_smtp_protocol::Reply;

use crate::support::{Behaviour, TestServer, count, eventually};

fn chunk(content: &str, last: &str) -> String {
    format!("BDAT {}{last}\r\n{content}", content.len())
}

#[tokio::test]
async fn chunks_become_one_message_and_their_content_is_never_a_command() {
    let first = "Subject: bdat\r\n\r\n";
    let second = ".starts with dot\r\nMAIL FROM:<evil@example.org>\r\nDATA\r\nQUIT\r\n.\r\n";
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_message("a@b.example", &["c@d.example"]).await;
    client.send(&chunk(first, "")).await;
    let progress = client.expect(250).await;
    assert_eq!(progress.to_string(), format!("250 2.0.0 {} octets received", first.len()));
    client.command("NOOP", 250).await;
    client.send(&chunk(second, " LAST")).await;
    client.expect(250).await;
    client.command("NOOP", 250).await;
    assert_eq!(server.records.bodies(), [format!("{first}{second}")]);
    assert_eq!(count(&server.records.sender_checks), 1);
    assert_eq!(server.server.memory().used(), 0);
}

#[tokio::test]
async fn data_and_chunks_cannot_be_mixed() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_data().await;
    client.send("BDAT 3\r\nabc\r\n.\r\n").await;
    client.expect(250).await;
    assert_eq!(server.records.bodies(), ["BDAT 3\r\nabc\r\n"]);

    client.begin_message("a@b.example", &["c@d.example"]).await;
    client.send(&chunk("abc", "")).await;
    client.expect(250).await;
    client.command("DATA", 503).await;
    client.command("RCPT TO:<c@d.example>", 503).await;
    client.command("MAIL FROM:<b@b.example>", 250).await;
    assert_eq!(server.records.messages().len(), 1);
    assert_eq!(server.records.refusals(), [503]);
}

#[tokio::test]
async fn an_unfinished_sequence_of_chunks_is_reported_as_refused() {
    let server = TestServer::start();
    for (command, code) in [("RSET", 250), ("QUIT", 221), ("FROB", 503)] {
        let mut client = server.greeted("open").await;
        client.begin_message("a@b.example", &["c@d.example"]).await;
        client.send(&chunk("hello", "")).await;
        client.expect(250).await;
        client.command(command, code).await;
    }

    assert_eq!(server.records.refusals(), [250, 221, 503]);
    assert!(server.records.messages().is_empty());
}

#[tokio::test]
async fn a_chunk_larger_than_announced_never_becomes_a_command_that_runs() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_message("a@b.example", &["c@d.example"]).await;
    client.send("BDAT 5\r\nab\r\nXMAIL FROM:<evil@example.org>\r\n").await;
    client.expect_each(&[250, 503]).await;
    assert_eq!(count(&server.records.sender_checks), 1);
    assert!(server.records.messages().is_empty());
}

#[tokio::test]
async fn a_malformed_chunk_size_is_a_syntax_error() {
    let server = TestServer::start();
    for line in ["BDAT -1", "BDAT 99999999999999999999", "BDAT abc", "BDAT"] {
        let mut client = server.greeted("open").await;
        client.begin_message("a@b.example", &["c@d.example"]).await;
        client.command(line, 501).await;
    }

    assert!(server.records.messages().is_empty());
}

#[tokio::test]
async fn chunks_over_the_size_limit_are_read_and_refused() {
    let server = TestServer::with_options(|options| options.max_message_size = 2000);
    let mut client = server.greeted("open").await;
    client.begin_message("a@b.example", &["c@d.example"]).await;
    let content = "x".repeat(1500);
    client.send(&chunk(&content, "")).await;
    client.expect(250).await;
    client.send(&chunk(&content, "")).await;
    client.expect(552).await;
    client.send(&chunk(&content, " LAST")).await;
    assert_eq!(client.expect(552).await.enhanced_code(), Some("5.3.4"));
    client.command("NOOP", 250).await;
    assert!(server.records.messages().is_empty());
    assert_eq!(server.records.refusals(), [552]);
    assert_eq!(server.server.memory().used(), 0);
}

#[tokio::test]
async fn a_message_refused_at_its_first_chunk_is_still_read_to_its_end() {
    let refusal = Reply::new(451, Some("4.7.0"), "Server busy");
    let server = TestServer::with_behaviour(Behaviour { start_refusal: Some(refusal), ..Behaviour::default() });
    let mut client = server.greeted("open").await;
    client.begin_message("a@b.example", &["c@d.example"]).await;
    client.send(&chunk("Subject: s\r\n\r\npart\n", "")).await;
    client.expect(451).await;
    client.send(&chunk("part two\r\n", " LAST")).await;
    client.expect(451).await;
    client.command("NOOP", 250).await;
    assert!(server.records.messages().is_empty() && server.records.refusals().is_empty());
}

#[tokio::test]
async fn a_client_that_leaves_between_chunks_is_reported() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.begin_message("a@b.example", &["c@d.example"]).await;
    client.send(&chunk("hello", "")).await;
    client.expect(250).await;
    drop(client);
    eventually("the refusal is reported", || server.records.refusals() == [421]).await;
}
