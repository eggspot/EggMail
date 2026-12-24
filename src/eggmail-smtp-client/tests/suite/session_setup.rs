use std::io;
use std::net::Ipv4Addr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eggmail_smtp_client::{ClientErrorKind, ClientOptions, Credentials, Stage, Target};
use eggmail_smtp_protocol::Capabilities;
use eggmail_testkit::{ScriptedPeer, ScriptedServer};
use eggmail_tls::{TlsFailure, TlsRequirements};
use tokio::net::TcpListener;

use crate::support::{HOST, Receiver, connect, connected, envelope_to, message, options, plain, refused};

#[tokio::test]
async fn an_upgraded_connection_knows_its_peer_and_what_is_offered_after_the_handshake() {
    let receiver = Receiver::start();
    let mut connection = connected(receiver.target(TlsRequirements::verified(HOST))).await;
    let tls = connection.tls();
    assert!(tls.was_offered && tls.is_encrypted() && tls.is_verified() && !tls.fell_back_to_plaintext);
    assert_eq!(tls.negotiated.as_ref().map(|negotiated| negotiated.protocol), Some("Tls13"));
    let peer = tls.peer.as_ref().and_then(|peer| peer.certificate.as_ref()).expect("the certificate");
    assert!(peer.subject.contains("CN=localhost"), "{}", peer.subject);
    assert!(connection.capabilities().pipelining && !connection.capabilities().start_tls);
    let report =
        connection.send(&envelope_to(&["r@dest.example"]), message("Hi\r\n").as_bytes()).await.expect("a report");
    assert!(report.is_delivered());
    assert_eq!(connection.local_address(), Some(Ipv4Addr::LOCALHOST.into()));
}

#[tokio::test]
async fn a_server_with_the_wrong_name_is_refused_only_when_it_must_be_verified() {
    let receiver = Receiver::start();
    let error = refused(receiver.target(TlsRequirements::verified("other.test"))).await;
    assert_eq!(error.stage, Stage::StartTls);
    assert_eq!(error.local_address, Some(Ipv4Addr::LOCALHOST.into()));
    let ClientErrorKind::HandshakeFailed { peer: Some(peer), .. } = error.kind else {
        panic!("{error}");
    };
    assert_eq!(peer.failure, Some(TlsFailure::CertificateHostMismatch));

    let connection = connected(receiver.target(TlsRequirements::encrypted("other.test"))).await;
    assert!(connection.tls().is_encrypted() && !connection.tls().is_verified());
}

async fn server_that_says(hello: &'static str, reply_to_start_tls: &'static str) -> ScriptedServer {
    ScriptedServer::start(move |mut peer: ScriptedPeer| async move {
        peer.send("220 x ESMTP\r\n").await?;
        peer.answer(hello).await?;
        if !reply_to_start_tls.is_empty() {
            assert_eq!(peer.answer(reply_to_start_tls).await?, "STARTTLS");
        }

        peer.wait_for_close().await
    })
    .await
}

#[tokio::test]
async fn missing_encryption_is_an_error_only_when_it_is_required() {
    let without = server_that_says("250-x\r\n250 PIPELINING\r\n", "").await;
    let refusing = server_that_says("250-x\r\n250 STARTTLS\r\n", "454 4.7.0 not now\r\n").await;
    let error = refused(Target::new(without.address, TlsRequirements::encrypted(HOST))).await;
    assert!(matches!(error.kind, ClientErrorKind::StartTlsNotOffered), "{error}");
    let error = refused(Target::new(refusing.address, TlsRequirements::encrypted(HOST))).await;
    assert!(matches!(&error.kind, ClientErrorKind::StartTlsRefused(reply) if reply.code() == 454), "{error}");

    for (server, was_offered) in [(without, false), (refusing, true)] {
        let connection = connected(Target::new(server.address, TlsRequirements::opportunistic(HOST))).await;
        assert!(!connection.tls().is_encrypted() && connection.is_reusable());
        assert_eq!(connection.tls().was_offered, was_offered);
        assert!(connection.tls().fell_back_to_plaintext);
    }
}

#[tokio::test]
async fn data_sent_behind_the_reply_to_starttls_is_an_injection() {
    let server = server_that_says("250-x\r\n250 STARTTLS\r\n", "220 Go ahead\r\n250 2.0.0 injected\r\n").await;
    let error = refused(Target::new(server.address, TlsRequirements::opportunistic(HOST))).await;
    assert!(matches!(error.kind, ClientErrorKind::DataBeforeHandshake), "{error}");
}

#[tokio::test]
async fn a_server_that_refuses_the_client_is_quoted() {
    let server = ScriptedServer::start(|mut peer| async move {
        peer.send("554 5.3.2 go away\r\n").await?;
        peer.wait_for_close().await
    })
    .await;
    let error = refused(plain(server.address)).await;
    assert_eq!(error.stage, Stage::Greeting);
    assert!(matches!(&error.kind, ClientErrorKind::Refused(reply) if reply.code() == 554), "{error}");
}

#[tokio::test]
async fn a_closed_port_a_silent_server_and_a_wrong_protocol_are_told_apart() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await.expect("a free port");
    let closed = listener.local_addr().expect("an address");
    drop(listener);
    let error = refused(plain(closed)).await;
    assert!(matches!((error.stage, &error.kind), (Stage::Connect, ClientErrorKind::Broken(_))), "{error}");

    let silent = ScriptedServer::start(|mut peer| async move { peer.stay_silent().await }).await;
    let options = ClientOptions { greeting_timeout: Duration::from_millis(200), ..options() };
    let error = connect(plain(silent.address), options).await.err().expect("no greeting");
    assert!(matches!((error.stage, &error.kind), (Stage::Greeting, ClientErrorKind::TimedOut)), "{error}");

    let web_server = ScriptedServer::start(|mut peer| async move {
        peer.send("HTTP/1.1 400 Bad Request\r\n\r\n").await?;
        peer.wait_for_close().await
    })
    .await;
    let error = refused(plain(web_server.address)).await;
    assert!(matches!(error.kind, ClientErrorKind::InvalidReply), "{error}");
}

#[tokio::test]
async fn a_server_that_does_not_know_ehlo_is_greeted_with_helo() {
    let server = ScriptedServer::start(|mut peer| async move {
        peer.send("220 old\r\n").await?;
        assert_eq!(peer.answer("502 what?\r\n").await?, "EHLO client.test");
        assert_eq!(peer.answer("250-old\r\n250 PIPELINING\r\n").await?, "HELO client.test");
        peer.wait_for_close().await
    })
    .await;
    let connection = connected(plain(server.address)).await;
    assert_eq!(*connection.capabilities(), Capabilities::default());
}

#[tokio::test]
async fn a_relay_is_authenticated_over_tls() {
    let receiver = Receiver::start();
    let mut connection = connected(receiver.relay_target("secret")).await;
    assert!(connection.tls().is_verified());
    let report =
        connection.send(&envelope_to(&["r@dest.example"]), message("Hi\r\n").as_bytes()).await.expect("a report");
    assert!(report.is_delivered());

    let error = refused(receiver.relay_target("wrong")).await;
    assert_eq!(error.stage, Stage::Authentication);
    assert!(matches!(&error.kind, ClientErrorKind::Refused(reply) if reply.code() == 535), "{error}");
}

fn with_credentials(target: Target) -> Target {
    let credentials = Credentials { user_name: "relay".to_owned(), password: "secret".to_owned() };
    Target { credentials: Some(credentials), ..target }
}

#[tokio::test]
async fn credentials_are_never_sent_without_tls_unless_tls_is_switched_off() {
    let server = server_that_says("250-x\r\n250 AUTH PLAIN LOGIN\r\n", "").await;
    let error = refused(with_credentials(Target::new(server.address, TlsRequirements::opportunistic(HOST)))).await;
    assert!(matches!(error.kind, ClientErrorKind::CredentialsNeedTls), "{error}");
}

async fn authenticate_with(offer: &'static str) -> (Result<(), ClientErrorKind>, Vec<String>) {
    let lines = Arc::new(Mutex::new(Vec::new()));
    let recorded = Arc::clone(&lines);
    let server = ScriptedServer::start(move |mut peer| {
        let recorded = Arc::clone(&recorded);
        async move {
            peer.send("220 x ESMTP\r\n").await?;
            loop {
                let line = peer.read_line().await?;
                let reply = match line.as_str() {
                    "EHLO client.test" => format!("250-x\r\n250 {offer}\r\n"),
                    "AUTH LOGIN" => "334 VXNlcm5hbWU6\r\n".to_owned(),
                    "cmVsYXk=" => "334 UGFzc3dvcmQ6\r\n".to_owned(),
                    _ => "235 ok\r\n".to_owned(),
                };
                recorded.lock().map_err(|_| io::ErrorKind::Other)?.push(line);
                peer.send(&reply).await?;
            }
        }
    })
    .await;
    let outcome = connect(with_credentials(plain(server.address)), options()).await;
    let lines = lines.lock().expect("the recorded lines").clone();
    (outcome.map(|_| ()).map_err(|error| error.kind), lines)
}

#[tokio::test]
async fn the_first_known_mechanism_that_is_offered_is_used() {
    let (outcome, lines) = authenticate_with("AUTH CRAM-MD5 LOGIN PLAIN").await;
    assert!(outcome.is_ok());
    assert_eq!(lines, ["EHLO client.test", "AUTH PLAIN AHJlbGF5AHNlY3JldA==", "EHLO client.test"]);

    let (outcome, lines) = authenticate_with("AUTH CRAM-MD5 LOGIN").await;
    assert!(outcome.is_ok());
    assert_eq!(lines[1..4], ["AUTH LOGIN", "cmVsYXk=", "c2VjcmV0"]);

    let (outcome, lines) = authenticate_with("AUTH CRAM-MD5").await;
    assert!(matches!(outcome, Err(ClientErrorKind::Refused(reply)) if reply.code() == 504));
    assert_eq!(lines.len(), 1);
}
