use std::time::Duration;

use eggmail_smtp_protocol::{Capabilities, Reply};
use eggmail_testkit::RawSmtpClient;

use crate::support::{Behaviour, HOST_NAME, TestServer, count, eventually};

#[tokio::test]
async fn the_greeting_and_the_offered_extensions_are_sent() {
    let server = TestServer::start();
    let mut client = server.connect("open").await;
    assert!(client.expect(220).await.lines().any(|line| line.contains(HOST_NAME)));
    let offered = client.ehlo().await;
    let expected = Capabilities {
        pipelining: true,
        eight_bit_mime: true,
        smtp_utf8: true,
        chunking: true,
        enhanced_status_codes: true,
        max_message_size: Some(25 * 1024 * 1024),
        ..Capabilities::default()
    };
    assert_eq!(offered, expected);
    client.command("QUIT", 221).await;
    client.expect_close().await;
}

#[tokio::test]
async fn enhanced_codes_are_sent_only_after_ehlo() {
    let server = TestServer::start();
    let mut client = server.connect("open").await;
    client.expect(220).await;
    assert_eq!(client.command("NOOP", 250).await.enhanced_code(), None);
    client.command("HELO client.test", 250).await;
    assert_eq!(client.command("NOOP", 250).await.enhanced_code(), None);
    client.ehlo().await;
    assert_eq!(client.command("NOOP", 250).await.enhanced_code(), Some("2.0.0"));
}

#[tokio::test]
async fn commands_out_of_order_are_refused() {
    let server = TestServer::start();
    let mut client = server.connect("open").await;
    client.expect(220).await;
    for (line, code) in [
        ("MAIL FROM:<a@b.example>", 503),
        ("EHLO x.test", 250),
        ("RCPT TO:<a@b.example>", 503),
        ("DATA", 503),
        ("MAIL FROM:<a@b.example>", 250),
        ("MAIL FROM:<a@b.example>", 503),
        ("DATA", 554),
        ("RSET", 250),
        ("NOOP", 250),
        ("FROB", 500),
        ("VRFY someone", 252),
        ("EXPN list", 502),
        ("HELP", 214),
        ("MAIL FROM:<>", 250),
        ("RCPT TO:<reject@d.example>", 550),
    ] {
        client.command(line, code).await;
    }
}

#[tokio::test]
async fn pipelined_commands_are_answered_in_order() {
    let server = TestServer::start();
    let mut client = server.connect("open").await;
    client.expect(220).await;
    client
        .send("EHLO p.test\r\nMAIL FROM:<a@b.example>\r\nRCPT TO:<c@d.example>\r\nRCPT TO:<e@f.example>\r\nDATA\r\n")
        .await;
    client.expect_each(&[250, 250, 250, 250, 354]).await;
    client.send("X: y\r\n\r\nbody\r\n.\r\nQUIT\r\n").await;
    client.expect_each(&[250, 221]).await;
    assert_eq!(server.records.only_message().recipients, ["c@d.example", "e@f.example"]);
}

#[tokio::test]
async fn a_line_that_is_too_long_or_has_a_bare_line_ending_closes_the_connection() {
    let server = TestServer::start();
    let long_line = format!("NOOP {}\r\n", "a".repeat(5000));
    for line in [long_line.as_str(), "NOOP\n", "RSET\rNOOP\r\n"] {
        let mut client = server.connect("open").await;
        client.expect(220).await;
        client.send(line).await;
        client.expect(500).await;
        client.expect_close().await;
    }
}

#[tokio::test]
async fn too_many_errors_close_the_connection() {
    let server = TestServer::with_options(|options| options.max_errors_per_session = 3);
    let mut client = server.greeted("open").await;
    client.command("FROB", 500).await;
    client.command("FROB", 500).await;
    client.command("FROB", 500).await;
    client.expect(421).await;
    client.expect_close().await;
}

#[tokio::test]
async fn a_connection_can_be_refused_by_the_handler() {
    let refusal = Reply::new(554, Some("5.7.1"), "blocked");
    let server =
        TestServer::with_behaviour(Behaviour { connection_refusal: Some(refusal), ..Behaviour::default() });
    let mut client = server.connect("open").await;
    client.expect(554).await;
    client.expect_close().await;
}

#[tokio::test]
async fn a_server_that_accepts_no_mail_refuses_new_connections_and_new_transactions() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    server.server.set_accepting_mail(false);
    client.command("NOOP", 250).await;
    client.command("MAIL FROM:<a@b.example>", 421).await;
    client.expect_close().await;
    server.connect("open").await.expect(421).await;
    server.server.set_accepting_mail(true);
    server.connect("open").await.expect(220).await;
}

async fn assert_timed_out(client: &mut RawSmtpClient) {
    assert_eq!(client.expect(421).await.enhanced_code().unwrap_or("4.4.2"), "4.4.2");
    client.expect_close().await;
}

#[tokio::test]
async fn a_silent_client_is_disconnected() {
    let server = TestServer::with_options(|options| {
        options.greeting_timeout = Duration::from_millis(300);
        options.command_timeout = Duration::from_millis(300);
        options.data_timeout = Duration::from_millis(300);
    });
    let mut silent = server.connect("open").await;
    silent.expect(220).await;
    assert_timed_out(&mut silent).await;

    let mut silent_after_ehlo = server.greeted("open").await;
    assert_timed_out(&mut silent_after_ehlo).await;

    let mut silent_in_data = server.greeted("open").await;
    silent_in_data.begin_data().await;
    silent_in_data.send("Subject: partial\r\n").await;
    assert_timed_out(&mut silent_in_data).await;
    assert_eq!(server.records.refusals(), [421]);
}

#[tokio::test]
async fn many_sessions_run_at_the_same_time() {
    const SESSIONS: usize = 50;
    let server = TestServer::start();
    let sessions: Vec<_> = (0..SESSIONS)
        .map(|number| {
            let address = server.server.address_of("open").expect("the open listener");
            tokio::spawn(async move {
                let mut client = RawSmtpClient::connect(address).await;
                client.expect(220).await;
                client.ehlo().await;
                let reply = client.send_message(&format!("Subject: {number}\r\n\r\nbody\r\n")).await;
                assert_eq!(reply.code(), 250);
                client.command("QUIT", 221).await;
            })
        })
        .collect();
    for session in sessions {
        session.await.expect("a complete session");
    }

    assert_eq!(server.records.messages().len(), SESSIONS);
    let records = &server.records;
    eventually("every handler is gone", || count(&records.ended_sessions) == SESSIONS).await;
}
