use std::sync::Arc;

use eggmail_core::SystemClock;
use eggmail_smtp_client::{ClientOptions, Envelope, SmtpConnection, Target};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::InboundVerdict;
use eggmail_testkit::{LocalhostTls, RawSmtpClient};
use eggmail_tls::{TlsRequirements, TrustStore};

use crate::inbound_rig::{ANYONE, InboundRig, InboundSetup, Mail, SENDER, SUPPORT, mail};
use crate::intake_rig::{address, send};

const DOTTED: &str = "a\r\n.b\r\n..c\r\n.\r\nd";

fn smuggled() -> String {
    format!(
        "MAIL FROM:<evil@sender.test>\r\nRCPT TO:<{ANYONE}>\r\nDATA\r\nSubject: smuggled\r\n\r\nsmuggled body\r\n.\r\n"
    )
}

fn about(subject: &str) -> String {
    Mail { subject, ..Mail::default() }.text()
}

async fn begin(rig: &InboundRig) -> RawSmtpClient {
    let mut client = rig.connect().await;
    client.begin_message(SENDER, &[SUPPORT]).await;
    client
}

async fn begin_data(rig: &InboundRig) -> RawSmtpClient {
    let mut client = begin(rig).await;
    client.command("DATA", 354).await;
    client
}

async fn read_to_the_end(client: &mut RawSmtpClient) {
    if client.try_send(b"QUIT\r\n").await.is_ok() {
        while client.read_reply().await.is_some_and(|reply| !matches!(reply.code(), 221 | 421)) {}
    }
}

async fn send_in_one_chunk(client: &mut RawSmtpClient, message: &str) -> Reply {
    client.send(&format!("BDAT {} LAST\r\n{message}", message.len())).await;
    client.read_reply().await.expect("a reply to the chunk")
}

async fn send_with_our_client(rig: &InboundRig, message: &str, prefers_chunking: bool) {
    let trust = TrustStore::trusting([LocalhostTls::shared().authority.encoded.as_slice()]);
    let options = ClientOptions { prefers_chunking, ..ClientOptions::default() };
    let target = Target::new(rig.door.address(), TlsRequirements::verified("localhost"));
    let connection = SmtpConnection::connect(target, Arc::new(options), &trust, Arc::new(SystemClock)).await;
    let mut connection = connection.unwrap_or_else(|error| panic!("connected: {error:?}"));
    assert!(connection.tls().is_verified());
    let envelope = Envelope {
        sender: address(SENDER),
        recipients: vec![address(SUPPORT)],
        needs_smtp_utf8: false,
        has_eight_bit_content: false,
    };
    let report = connection.send(&envelope, message.as_bytes()).await.expect("a report");
    assert!(report.is_delivered(), "{report:?}");
    connection.quit().await;
}

on_both_stores! {
    async fn a_message_with_next_to_nothing_in_it_is_stored_or_refused_and_can_be_read_back(store) {
        let rig = InboundRig::start(store).await;
        for body in ["", "\r\n", "\r\n\r\n\r\n", "X\r\n", "Subject: only a subject\r\n"] {
            let mut client = begin_data(&rig).await;
            client.send(&format!("{body}.\r\n")).await;
            let reply = client.read_reply().await.expect("a reply to the message");
            let mut received = rig.store.received(&rig.acme).await;
            match reply.code() {
                250 => {
                    let message = received.pop().expect("the message is stored");
                    assert_eq!(message.auth.dmarc, InboundVerdict::PermError, "{body:?}");
                    let raw = rig.store.received_raw(&message).await;
                    assert!(raw.starts_with("Received: ") && raw.ends_with(body), "{body:?}: {raw}");
                    rig.store.inbound.delete(rig.acme.id, message.id).await.expect("the message is deleted");
                }
                code => assert_eq!(code, 554, "{body:?}: {reply}"),
            }

            assert!(received.is_empty(), "{body:?}");
        }
    }

    async fn our_own_client_brings_the_same_bytes_over_tls_in_data_and_in_chunks(store) {
        let setup = InboundSetup { offers_tls: true, ..InboundSetup::default() };
        let rig = InboundRig::start_with(store, setup).await;
        let messages = [false, true].map(|in_chunks| {
            let subject = if in_chunks { "in chunks" } else { "in data" };
            (in_chunks, subject, Mail { subject, body: DOTTED, ..Mail::default() }.text())
        });
        for (in_chunks, _, message) in &messages {
            send_with_our_client(&rig, message, *in_chunks).await;
        }

        let received = rig.store.received(&rig.acme).await;
        assert_eq!(received.len(), messages.len());
        for (_, subject, message) in &messages {
            let stored = received.iter().find(|stored| stored.subject.as_deref() == Some(*subject));
            let stored = stored.unwrap_or_else(|| panic!("'{subject}' is not stored"));
            assert!(stored.tls_used, "{subject}");
            let raw = rig.store.received_raw(stored).await;
            assert!(raw.ends_with(message) && raw.contains("with ESMTPS"), "{subject}: {raw}");
        }
    }
}

on_sqlite_store! {
    async fn a_mail_parameter_is_accepted_or_refused_and_the_session_goes_on(store) {
        let rig = InboundRig::start(store).await;
        let mut client = rig.connect().await;
        let cases = [
            ("SIZE=abc", false),
            ("SIZE=-1", false),
            ("SIZE=", false),
            ("SIZE=99999999999999999999999", false),
            ("SIZE=1 SIZE=2", false),
            ("BODY=BINARYMIME", false),
            ("BODY=9BIT", false),
            ("SMTPUTF8=1", false),
            ("X-UNKNOWN=1", false),
            ("RET=FULL", true),
            ("ENVID=x", true),
            ("AUTH=<>", true),
            ("SIZE=100 BODY=8BITMIME SMTPUTF8", true),
        ];
        for (parameters, is_accepted) in cases {
            client.send(&format!("MAIL FROM:<{SENDER}> {parameters}\r\n")).await;
            let reply = client.read_reply().await.expect("a reply");
            let is_expected = match reply.code() {
                250 => is_accepted,
                500 | 501 | 504 | 555 => !is_accepted,
                _ => false,
            };
            assert!(is_expected, "{parameters}: {reply}");
            client.command("RSET", 250).await;
        }

        assert_eq!(send(&mut client, SENDER, &[SUPPORT], &mail()).await.code(), 250);
        rig.received_by_acme().await;
    }

    async fn a_message_sent_byte_by_byte_is_stored_once_and_unchanged(store) {
        let rig = InboundRig::start(store).await;
        let message = Mail { body: DOTTED, ..Mail::default() }.text();
        let mut client = begin_data(&rig).await;
        for byte in format!("{}.\r\n", message.replace("\r\n.", "\r\n..")).bytes() {
            client.try_send(&[byte]).await.expect("the server reads");
        }

        client.expect(250).await;
        let stored = rig.received_by_acme().await;
        assert!(rig.store.received_raw(&stored).await.ends_with(&message));
    }

    async fn a_forged_end_of_data_never_stores_a_second_message(store) {
        let rig = InboundRig::start(store).await;
        let forgeries =
            ["\n.\r\n", "\r\n.\n", "\n.\n", "\r.\r", "\r.\r\n", "\r\n.\r\r\n", "\r\n.\0\r\n", "\r\n .\r\n"];
        for forged in forgeries {
            let mut client = begin_data(&rig).await;
            let _ = client.try_send(format!("Subject: x\r\n\r\nbody{forged}{}", smuggled()).as_bytes()).await;
            read_to_the_end(&mut client).await;
            assert!(rig.store.received(&rig.globex).await.is_empty(), "{forged:?}");
        }

        for message in rig.store.received(&rig.acme).await {
            assert_eq!((message.envelope_from.as_str(), message.envelope_to.as_str()), (SENDER, SUPPORT));
        }
    }

    async fn commands_behind_the_real_end_of_data_start_a_transaction_of_their_own(store) {
        let rig = InboundRig::start(store).await;
        let mut client = begin_data(&rig).await;
        let next = format!("MAIL FROM:<carol@sender.test>\r\nRCPT TO:<{ANYONE}>\r\nDATA\r\n");
        client.send(&format!("{}.\r\n{next}", about("first"))).await;
        client.expect_each(&[250, 250, 250, 354]).await;
        client.send(&format!("{}.\r\n", about("second"))).await;
        client.expect(250).await;

        let first = rig.received_by_acme().await;
        assert_eq!(first.subject.as_deref(), Some("first"));
        assert!(!rig.store.received_raw(&first).await.contains("second"));
        let second = rig.received_by_globex().await;
        assert_eq!((second.envelope_from.as_str(), second.subject.as_deref()), ("carol@sender.test", Some("second")));
    }

    async fn a_dot_line_in_a_chunk_is_text_and_a_bare_line_ending_or_nul_refuses_the_chunk(store) {
        let rig = InboundRig::start(store).await;
        for start in ["line\nbare\r\n", "line\rbare\r\n", "nul\0here\r\n", "body\n.\r\n"] {
            let mut client = begin(&rig).await;
            let reply = send_in_one_chunk(&mut client, &format!("Subject: x\r\n\r\n{start}{}", smuggled())).await;
            assert!(reply.code() >= 500, "{start:?}: {reply}");
            read_to_the_end(&mut client).await;
            assert!(rig.has_received_nothing().await, "{start:?}");
        }

        let message = format!("Subject: x\r\n\r\nbody\r\n.\r\n{}", smuggled());
        assert_eq!(send_in_one_chunk(&mut begin(&rig).await, &message).await.code(), 250);
        let stored = rig.received_by_acme().await;
        assert!(rig.store.received_raw(&stored).await.ends_with(&message));
    }
}
