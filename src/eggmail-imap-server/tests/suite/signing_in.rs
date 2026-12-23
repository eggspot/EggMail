use std::time::Duration;

use eggmail_smtp_protocol::sasl::encode_base64;
use eggmail_testkit::RawImapClient;
use tokio::io::AsyncReadExt;
use tokio::net::TcpStream;

use crate::support::{PASSWORD, TestServer, USER};

fn response(authorization_id: &str, user_name: &str, password: &str) -> String {
    encode_base64(&format!("{authorization_id}\0{user_name}\0{password}"))
}

#[tokio::test]
async fn a_client_signs_in_with_each_way_offered() {
    let server = TestServer::start();
    let credentials = response("", USER, PASSWORD);
    let own_name = response(USER, USER, PASSWORD);
    let commands = [
        format!("LOGIN {USER} \"{PASSWORD}\""),
        format!("LOGIN {{{}+}}\r\n{USER} \"{PASSWORD}\"", USER.len()),
        format!("AUTHENTICATE PLAIN {credentials}"),
        format!("authenticate plain {own_name}"),
    ];
    for command in commands {
        let mut client = server.connect().await;
        let answer = client.ok(&command).await;
        assert!(answer.status.contains("[CAPABILITY IMAP4rev1 ") && answer.status.contains(" QRESYNC"), "{answer:?}");
        client.ok("SELECT INBOX").await;
    }

    let mut client = server.connect().await;
    let tag = client.start("AUTHENTICATE PLAIN").await;
    assert_eq!(client.line().await, "+ ");
    client.send(&format!("{credentials}\r\n")).await;
    assert!(client.finish(&tag).await.is_ok());
}

#[tokio::test]
async fn the_greeting_says_what_can_be_done_before_signing_in() {
    let server = TestServer::start();
    let mut client = RawImapClient::try_connect(server.address()).await.expect("a connection");
    let greeting = client.line().await;
    assert!(greeting.starts_with("* OK [CAPABILITY IMAP4rev1 SASL-IR "), "{greeting}");
    assert!(greeting.contains(" AUTH=PLAIN]"), "{greeting}");
    assert_eq!(client.ok("CAPABILITY").await.only().matches("AUTH=PLAIN").count(), 1);
    assert_eq!(client.ok("ID (\"name\" \"Test\")").await.only(), "* ID (\"name\" \"EggMail\")");
    client.ok("NOOP").await;
    client.refused("STARTTLS", "BAD").await;
    client.refused("SELECT INBOX", "BAD").await;
    client.refused("AUTHENTICATE GSSAPI", "NO").await;
    let farewell = client.ok("LOGOUT").await;
    assert_eq!(farewell.only(), "* BYE Goodbye");
    client.expect_close().await;
    assert_eq!(server.sign_in_attempts(), 0);
}

#[tokio::test]
async fn wrong_credentials_are_refused_and_then_end_the_connection() {
    let server = TestServer::start();
    let mut client = server.connect().await;
    let commands = [
        format!("LOGIN {USER} wrong"),
        format!("AUTHENTICATE PLAIN {}", response("", "nobody@example.org", PASSWORD)),
    ];
    for command in commands {
        client.refused(&command, "NO [AUTHENTICATIONFAILED]").await;
    }

    let for_someone_else = response("bob@example.org", USER, PASSWORD);
    client.refused(&format!("AUTHENTICATE PLAIN {for_someone_else}"), "NO [AUTHORIZATIONFAILED]").await;
    assert_eq!(client.line().await, "* BYE Too many failed attempts to sign in");
    client.expect_close().await;
    assert_eq!(server.sign_in_attempts(), 2);
}

#[tokio::test]
async fn a_client_that_is_locked_out_is_sent_away_at_once() {
    let server = TestServer::start();
    let mut client = server.connect().await;
    client.refused("LOGIN blocked@example.org x", "NO [AUTHENTICATIONFAILED] Too many").await;
    assert!(client.line().await.starts_with("* BYE "));
    let mut client = server.connect().await;
    client.refused("LOGIN unlucky@example.org x", "NO [UNAVAILABLE]").await;
    client.ok(&format!("LOGIN {USER} \"{PASSWORD}\"")).await;
}

#[tokio::test]
async fn unreadable_credentials_are_a_bad_command() {
    let server = TestServer::start();
    let mut client = server.connect().await;
    for given in ["!!!", "=", &encode_base64("no separators"), &response("", "", "x")] {
        client.refused(&format!("AUTHENTICATE PLAIN {given}"), "BAD").await;
    }

    let tag = client.start("AUTHENTICATE PLAIN").await;
    assert_eq!(client.line().await, "+ ");
    client.send("*\r\n").await;
    assert!(client.finish(&tag).await.status.starts_with("BAD"));
    client.ok(&format!("LOGIN {USER} \"{PASSWORD}\"")).await;
    client.refused(&format!("LOGIN {USER} \"{PASSWORD}\""), "BAD").await;
}

#[tokio::test]
async fn nobody_stays_without_signing_in() {
    let server = TestServer::with_options(|options| options.sign_in_timeout = Duration::from_millis(300));
    let mut client = server.connect().await;
    client.ok("NOOP").await;
    assert_eq!(client.line().await, "* BYE Signing in took too long");
    client.expect_close().await;
}

#[tokio::test]
async fn only_encrypted_connections_are_served() {
    let server = TestServer::with_options(|options| options.tls_handshake_timeout = Duration::from_millis(200));
    let mut stream = TcpStream::connect(server.address()).await.expect("a connection");
    let mut answer = Vec::new();
    let _ = stream.read_to_end(&mut answer).await;
    assert!(!answer.starts_with(b"* OK"), "{answer:?}");
}
