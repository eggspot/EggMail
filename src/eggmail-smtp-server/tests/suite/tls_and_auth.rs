use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::SystemClock;
use eggmail_smtp_protocol::Capabilities;
use eggmail_smtp_server::{ListenerMode, ListenerRole, ServerOptions, StartError};
use eggmail_testkit::RawSmtpClient;
use rustls::ProtocolVersion;
use rustls::version::{TLS12, TLS13};

use crate::support::{Behaviour, TestServer, count, default_options, eventually, local_listener};

const VALID_PLAIN_AUTH: &str = "AUTH PLAIN AHVzZXIAcGFzcw==";

async fn upgraded(server: &TestServer, listener: &str) -> RawSmtpClient {
    let mut client = server.greeted(listener).await;
    client.command("STARTTLS", 220).await;
    client.start_tls().await.expect("a TLS connection");
    client
}

#[tokio::test]
async fn a_submission_is_encrypted_then_authenticated_then_accepted() {
    let server = TestServer::with_options(|options| options.max_errors_per_session = 50);
    let mut client = server.connect("submission").await;
    client.expect(220).await;
    let before = client.ehlo().await;
    assert!(before.start_tls && before.auth_mechanisms.is_empty());
    for line in [VALID_PLAIN_AUTH, "AUTH LOGIN", "AUTH LOGIN dXNlcg=="] {
        client.command(line, 538).await;
    }

    client.command("MAIL FROM:<a@b.example>", 530).await;
    assert_eq!(count(&server.records.auth_attempts), 0);
    client.command("STARTTLS", 220).await;
    client.start_tls().await.expect("a TLS connection");
    client.command("MAIL FROM:<a@b.example>", 503).await;
    let after = client.ehlo().await;
    assert!(!after.start_tls);
    assert_eq!(after.auth_mechanisms, ["PLAIN", "LOGIN"]);
    client.command("STARTTLS", 503).await;
    client.command("MAIL FROM:<a@b.example>", 530).await;
    client.command("RCPT TO:<c@d.example>", 503).await;
    client.command("AUTH PLAIN AHVzZXIAd3Jvbmc=", 535).await;
    client.command("MAIL FROM:<a@b.example>", 530).await;
    client.command(VALID_PLAIN_AUTH, 235).await;
    assert_eq!(client.send_message("S: x\r\n\r\nsecure body\r\n").await.code(), 250);

    let message = server.records.only_message();
    assert_eq!((message.user.as_deref(), message.is_encrypted), (Some("user"), true));
    assert!(message.received_header.contains(" with ESMTPSA id "));
    assert!(message.received_header.contains("\r\n\t(Tls13 TLS_"), "{}", message.received_header);
    assert_eq!(count(&server.records.sender_checks), 1);
}

#[tokio::test]
async fn one_session_has_one_authentication() {
    let server = TestServer::start();
    let mut client = server.encrypted().await;
    client.command(VALID_PLAIN_AUTH, 235).await;
    client.command(VALID_PLAIN_AUTH, 503).await;
    client.command("EHLO again.test", 250).await;
    client.command("MAIL FROM:<a@b.example>", 250).await;
}

#[tokio::test]
async fn login_asks_for_the_name_and_the_password() {
    let server = TestServer::start();
    let mut client = server.encrypted().await;
    let user = STANDARD.encode("user");
    let prompt = client.command("AUTH LOGIN", 334).await;
    assert!(prompt.lines().eq([STANDARD.encode("Username:").as_str()]));
    let prompt = client.command(&user, 334).await;
    assert!(prompt.lines().eq([STANDARD.encode("Password:").as_str()]));
    client.command(&STANDARD.encode("wrong"), 535).await;
    client.command("AUTH PLAIN notbase64!", 501).await;
    client.command("AUTH PLAIN", 334).await;
    client.command("*", 501).await;
    client.command("AUTH PLAIN =", 501).await;
    client.command("AUTH CRAM-MD5", 504).await;
    client.command(&format!("AUTH LOGIN {user}"), 334).await;
    client.command(&STANDARD.encode("pass"), 235).await;
}

#[tokio::test]
async fn failed_authentications_count_as_errors() {
    let server = TestServer::with_options(|options| options.max_errors_per_session = 3);
    let mut client = server.encrypted().await;
    for _ in 0..3 {
        client.command("AUTH PLAIN AHVzZXIAYmFk", 535).await;
    }

    client.expect(421).await;
    client.expect_close().await;
}

#[tokio::test]
async fn plaintext_sent_behind_starttls_is_never_processed() {
    for injected in [
        "MAIL FROM:<evil@example.org>\r\n",
        "AUTH PLAIN AHVzZXIAcGFzcw==\r\n",
        "RSET\r\nMAIL FROM:<evil@example.org>\r\nRCPT TO:<c@d.example>\r\nDATA\r\n",
        "STARTTLS\r\n",
    ] {
        let server = TestServer::start();
        let mut client = server.greeted("submission").await;
        client.send(&format!("STARTTLS\r\n{injected}")).await;
        client.expect_close().await;
        let records = &server.records;
        assert_eq!(count(&records.sender_checks) + count(&records.auth_attempts), 0, "{injected:?}");
    }
}

#[tokio::test]
async fn plaintext_sent_instead_of_the_handshake_ends_the_connection() {
    let server = TestServer::start();
    let mut client = server.greeted("submission").await;
    client.command("STARTTLS", 220).await;
    client.send("MAIL FROM:<evil@example.org>\r\n").await;
    client.expect_close().await;
    assert_eq!(count(&server.records.sender_checks), 0);
}

#[tokio::test]
async fn nothing_said_before_starttls_survives_it() {
    let server = TestServer::with_options(|options| {
        options.listeners[0] = local_listener("open", ListenerMode::StartTls, ListenerRole::Inbound);
    });
    let mut client = server.greeted("open").await;
    client.command("MAIL FROM:<a@b.example>", 250).await;
    client.command("STARTTLS", 503).await;
    client.command("RSET", 250).await;
    client.command("STARTTLS", 220).await;
    client.start_tls().await.expect("a TLS connection");
    client.command("RCPT TO:<c@d.example>", 503).await;
    client.command("MAIL FROM:<a@b.example>", 503).await;
    client.ehlo().await;
    client.command("MAIL FROM:<a@b.example>", 250).await;
}

#[tokio::test]
async fn a_listener_for_other_servers_offers_no_authentication() {
    for role in [ListenerRole::Inbound, ListenerRole::Bounce] {
        let server = TestServer::with_options(|options| {
            options.listeners[0] = local_listener("open", ListenerMode::StartTls, role);
        });
        let mut client = upgraded(&server, "open").await;
        assert!(client.ehlo().await.auth_mechanisms.is_empty());
        client.command(VALID_PLAIN_AUTH, 502).await;
        assert_eq!(count(&server.records.auth_attempts), 0);
    }
}

#[tokio::test]
async fn a_plaintext_client_gets_no_smtp_reply_from_an_encrypted_listener() {
    let server = TestServer::start();
    let mut client = server.connect("smtps").await;
    client.send("EHLO x.test\r\nAUTH PLAIN AHVzZXIAcGFzcw==\r\n").await;
    let said = client.read_until_close().await;
    assert!(!said.windows(3).any(|bytes| bytes == b"220" || bytes == b"250"));
    assert_eq!(count(&server.records.auth_attempts), 0);
}

#[tokio::test]
async fn an_unfinished_handshake_times_out() {
    let server = TestServer::with_options(|options| options.tls_handshake_timeout = Duration::from_millis(300));
    let mut client = server.connect("smtps").await;
    client.try_send(&[0x16, 0x03, 0x01, 0x00]).await.expect("the server reads");
    client.expect_close().await;
}

#[tokio::test]
async fn both_current_protocol_versions_use_authenticated_encryption() {
    let server = TestServer::start();
    for (offered, expected) in [(&TLS12, ProtocolVersion::TLSv1_2), (&TLS13, ProtocolVersion::TLSv1_3)] {
        let mut client = server.connect("smtps").await;
        let (version, cipher_suite) = client.start_tls_with(&[offered]).await.expect("a TLS connection");
        assert_eq!(version, expected);
        let name = format!("{cipher_suite:?}");
        assert!(name.contains("GCM") || name.contains("CHACHA20"), "{name}");
        client.expect(220).await;
    }
}

fn client_hello_of_tls_1_1() -> Vec<u8> {
    let mut hello = vec![0x03, 0x02];
    hello.extend([0x42; 32]);
    hello.extend([0, 0, 4, 0xC0, 0x14, 0x00, 0x2F, 1, 0]);
    let mut handshake = vec![1, 0, 0, hello.len() as u8];
    handshake.extend(hello);
    let mut record = vec![0x16, 0x03, 0x01, 0, handshake.len() as u8];
    record.extend(handshake);
    record
}

#[tokio::test]
async fn an_older_protocol_version_is_refused() {
    const ALERT: u8 = 0x15;
    let server = TestServer::start();
    let mut client = server.connect("smtps").await;
    client.try_send(&client_hello_of_tls_1_1()).await.expect("the server reads");
    let answer = client.read_until_close().await;
    assert!(answer.first().is_none_or(|record_type| *record_type == ALERT), "{answer:?}");
}

#[tokio::test]
async fn clients_that_start_the_handshake_at_once_are_never_turned_away() {
    const CLIENTS: usize = 300;
    let server = TestServer::with_options(|options| options.max_connections_per_network = CLIENTS);
    let address = server.server.address_of("submission").expect("the submission listener");
    let clients: Vec<_> = (0..CLIENTS)
        .map(|_| {
            tokio::spawn(async move {
                let mut client = RawSmtpClient::connect(address).await;
                client.expect(220).await;
                client.ehlo().await;
                client.command("STARTTLS", 220).await;
                client.start_tls().await.expect("a TLS connection");
                client.ehlo().await
            })
        })
        .collect();
    for client in clients {
        let offered: Capabilities = client.await.expect("a complete session");
        assert!(!offered.start_tls);
    }

    eventually("every session ended", || server.server.open_connections() == 0).await;
}

#[tokio::test]
async fn a_listener_that_needs_tls_does_not_start_without_certificates() {
    let options = ServerOptions { certificates: None, ..default_options() };
    let started = TestServer::try_start(options, Behaviour::default(), Arc::new(SystemClock));
    let error = started.err().expect("no certificates");
    assert!(matches!(&error, StartError::MissingCertificates { listener } if listener == "submission"), "{error}");
}

#[tokio::test]
async fn an_address_in_use_is_reported_with_its_listener() {
    let running = TestServer::start();
    let address = running.server.address_of("open").expect("the open listener");
    let mut options = default_options();
    options.listeners[1].port = address.port();
    let started = TestServer::try_start(options, Behaviour::default(), Arc::new(SystemClock));
    let error = started.err().expect("the address is in use");
    assert!(matches!(&error, StartError::Listen { listener, .. } if listener == "submission"), "{error}");
}
