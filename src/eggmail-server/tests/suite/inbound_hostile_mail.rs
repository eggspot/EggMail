use std::fmt::Write as _;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::{LogLevel, ids};
use eggmail_storage::records::InboundMessage;
use http::StatusCode;
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};

use crate::api_rig::Client;
use crate::inbound_rig::{InboundRig, SENDER, SUPPORT, mail};
use crate::stores::only;

const MESSAGES: &str = "/api/v1/inbound/messages";
const SUBJECT_LIMIT: usize = 256;
const BIDI_CONTROLS: [std::ops::RangeInclusive<char>; 2] = ['\u{202a}'..='\u{202e}', '\u{2066}'..='\u{2069}'];

impl InboundRig {
    async fn deliver_bytes(&self, message: &[u8]) -> Option<InboundMessage> {
        let mut client = self.connect().await;
        client.begin_message(SENDER, &[SUPPORT]).await;
        client.command("DATA", 354).await;
        client.try_send(&[message, b".\r\n"].concat()).await.expect("the message is sent");
        let reply = client.read_reply().await.expect("an answer");
        if reply.code() != 250 {
            assert!(matches!(reply.code(), 552 | 554), "{reply}");
            assert!(self.has_received_nothing().await);
            return None;
        }

        Some(self.received_by_acme().await)
    }

    async fn delete_received(&self, message: &InboundMessage) {
        let is_deleted = self.store.inbound.delete(message.tenant_id, message.id).await;
        assert!(is_deleted.expect("the message can be deleted"));
    }

    fn logged_no_errors(&self) {
        let errors = self.store.log.at(LogLevel::Error);
        assert!(errors.is_empty(), "{errors:?}");
    }
}

async fn is_readable_over_the_api(client: &Client, message: &InboundMessage, name: &str) {
    let path = format!("{MESSAGES}/{}", ids::compact(message.id));
    let shown = client.get(&path).await.is_ok();
    let state = shown["content"]["state"].as_str().expect("a state");
    assert!(matches!(state, "available" | "no_body"), "{name}: {state}");
    let attachments = shown["content"]["attachments"].as_array().map_or(0, Vec::len);
    for index in 0..attachments.min(3) {
        let answer = client.get(&format!("{path}/attachments/{index}")).await;
        assert!(!answer.status.is_server_error(), "{name}, attachment {index}: {}", answer.status);
    }

    let raw = client.get(&format!("{path}/raw")).await;
    assert_eq!((raw.status, raw.body.len()), (StatusCode::OK, usize::try_from(message.size).expect("a size")));
}

fn nested(depth: usize) -> String {
    let mut message = "Subject: deep\r\nContent-Type: multipart/mixed; boundary=b0\r\n\r\n".to_owned();
    for level in 0..depth {
        let _ = write!(message, "--b{level}\r\nContent-Type: multipart/mixed; boundary=b{}\r\n\r\n", level + 1);
    }

    let _ = write!(message, "--b{depth}\r\nContent-Type: text/plain\r\n\r\nleaf\r\n");
    for level in (0..=depth).rev() {
        let _ = write!(message, "--b{level}--\r\n");
    }

    message
}

fn with_parts(count: usize) -> String {
    let mut message = "Subject: parts\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n".to_owned();
    for number in 0..count {
        let _ = write!(
            message,
            "--B\r\nContent-Type: text/plain\r\n\
             Content-Disposition: attachment; filename=\"f{number}.txt\"\r\n\r\nx\r\n"
        );
    }

    message + "--B--\r\n"
}

fn with_headers(count: usize) -> String {
    let headers: String = (0..count).map(|number| format!("X-H{number}: v{number}\r\n")).collect();
    format!("{headers}Subject: many\r\n\r\nbody\r\n")
}

fn hostile_messages() -> [(&'static str, String); 11] {
    let long_name = "n".repeat(900);
    let zeros = STANDARD.encode([0; 3000]);
    [
        ("300 levels of parts in parts", nested(300)),
        ("5,000 parts", with_parts(5_000)),
        ("3,000 headers", with_headers(3_000)),
        (
            "a base64 body that is not base64",
            "Subject: b64\r\nContent-Type: application/octet-stream\r\n\
             Content-Disposition: attachment; filename=\"a.bin\"\r\n\
             Content-Transfer-Encoding: base64\r\n\r\n!!!!%%%%====\r\n"
                .to_owned(),
        ),
        (
            "a quoted-printable body of soft line breaks",
            format!(
                "Subject: qp\r\nContent-Type: text/plain; charset=utf-8\r\n\
                 Content-Transfer-Encoding: quoted-printable\r\n\r\n{}",
                "=C3=A9=\r\n".repeat(4_000)
            ),
        ),
        (
            "an unknown character set",
            "Subject: =?x-nonexistent?q?hello?=\r\nContent-Type: text/plain; charset=x-nonexistent\r\n\r\nbody\r\n"
                .to_owned(),
        ),
        (
            "a file name of 900 characters",
            format!(
                "Subject: names\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n--B\r\nContent-Type: text/plain\r\n\
                 Content-Disposition: attachment; filename=\"{long_name}\\x00\"\r\n\r\ndata\r\n--B--\r\n"
            ),
        ),
        (
            "a boundary that never closes",
            "Subject: open\r\nContent-Type: multipart/mixed; boundary=B\r\n\r\n\
             --B\r\nContent-Type: text/plain\r\n\r\nnever closed\r\n"
                .to_owned(),
        ),
        (
            "40,000 nested elements",
            format!("Subject: html\r\nContent-Type: text/html\r\n\r\n{}\r\n", "<div>".repeat(40_000)),
        ),
        (
            "encoded words of zeros",
            format!(
                "Subject: =?utf-8?B?{zeros}?=\r\nFrom: =?utf-8?q?=00=ff=fe?= <bob@sender.test>\r\n\r\nbody\r\n"
            ),
        ),
        ("no body at all", "Subject: only a subject\r\n".to_owned()),
    ]
}

fn hostile_subjects() -> [(&'static str, Vec<u8>); 12] {
    [
        ("a NUL in an encoded word", b"=?utf-8?q?a=00b?=".to_vec()),
        ("half a surrogate pair in UTF-8", b"=?utf-8?b?7aCA?=".to_vec()),
        ("half a surrogate pair in UTF-16", b"=?utf-16be?b?2AA=?=".to_vec()),
        ("invalid UTF-8", b"\xc3\x28\xa0\xa1\xe2\x28\xa1\xf0\x28\x8c\xbc".to_vec()),
        ("overlong and cut sequences", b"\xc0\xaf\xe0\x80\xaf\xf4\x90\x80\x80\xe2\x82".to_vec()),
        ("text that changes its direction", "\u{202e}evil\u{202c} \u{200b}\u{200d}\u{2066}x\u{2069}".into()),
        ("5,000 characters", "s".repeat(5_000).into()),
        ("control characters", "tab\there\u{1}\u{2}\u{7f}\u{85}\u{2028}\u{2029}".into()),
        ("an emoji at the limit", format!("{}\u{1f600}\u{1f600}", "x".repeat(255)).into()),
        ("an unknown character set", b"=?x-unknown?q?hello?=".to_vec()),
        ("600 encoded words", "=?utf-8?q?ab?= ".repeat(600).into()),
        ("SQL", b"\\\"'; DROP TABLE inbound_message; --".to_vec()),
    ]
}

on_both_stores! {
    async fn hostile_mime_is_kept_as_it_came_and_read_without_an_error(store) {
        let rig = InboundRig::start(store).await;
        let client = rig.reading_key(&rig.acme).await;
        for (name, message) in hostile_messages() {
            let Some(received) = rig.deliver_bytes(message.as_bytes()).await else {
                continue;
            };
            let raw = rig.store.received_raw(&received).await;
            assert!(raw.ends_with(&message), "{name}");
            is_readable_over_the_api(&client, &received, name).await;
            rig.delete_received(&received).await;
        }

        rig.logged_no_errors();
    }

    async fn a_subject_of_a_stranger_is_made_harmless(store) {
        let rig = InboundRig::start(store).await;
        let client = rig.reading_key(&rig.acme).await;
        for (name, subject) in hostile_subjects() {
            let rest = b"\r\nFrom: bob@sender.test\r\nMessage-ID: <h1@sender.test>\r\n\r\nbody\r\n";
            let Some(received) = rig.deliver_bytes(&[b"Subject: ", &subject[..], rest].concat()).await else {
                continue;
            };
            let kept = received.subject.clone().unwrap_or_default();
            assert!(kept.chars().count() <= SUBJECT_LIMIT, "{name}: {kept:?}");
            let is_harmful = |letter: char| {
                letter.is_control() || BIDI_CONTROLS.iter().any(|controls| controls.contains(&letter))
            };
            assert!(!kept.contains(is_harmful), "{name}: {kept:?}");
            is_readable_over_the_api(&client, &received, name).await;
            let start: String = kept.chars().take(50).collect();
            let search = format!("{MESSAGES}?subject={}", utf8_percent_encode(&start, NON_ALPHANUMERIC));
            client.get(&search).await.is_ok();
            rig.delete_received(&received).await;
        }

        rig.logged_no_errors();
    }

    async fn names_of_a_stranger_are_kept_in_lower_case_or_refused(store) {
        let rig = InboundRig::start(store).await;
        let client = rig.reading_key(&rig.acme).await;
        let long_helo = format!("{}.test", "a".repeat(600));
        let long_sender = format!("{}@{}.test", "l".repeat(64), "d".repeat(60));
        let greeting = "mail.sender.test";
        let dialogs: [(&str, &[u8], &[u8]); 9] = [
            ("a very long greeting", long_helo.as_bytes(), b"bob@sender.test"),
            ("a NUL in the greeting", b"bad\0name.test", b"bob@sender.test"),
            ("8-bit text in the greeting", b"\xc3\xa9\xff\xfe.test", b"bob@sender.test"),
            ("an international sender", greeting.as_bytes(), "j\u{f6}rg@b\u{fc}cher.example".as_bytes()),
            ("invalid UTF-8 in the sender", greeting.as_bytes(), b"\xc3\x28@sender.test"),
            ("a long sender", greeting.as_bytes(), long_sender.as_bytes()),
            ("a sender in capitals", greeting.as_bytes(), b"BOB@SENDER.TEST"),
            ("a Turkish capital", greeting.as_bytes(), "\u{130}stanbul@sender.test".as_bytes()),
            ("a line break in the sender", greeting.as_bytes(), b"bob\r\nRSET\r\n@sender.test"),
        ];
        for (name, helo, sender) in dialogs {
            let mut client_connection = rig.door.connect_silently().await;
            let commands = [
                [b"EHLO ", helo, b"\r\n"].concat(),
                [b"MAIL FROM:<", sender, b"> SMTPUTF8\r\n"].concat(),
                format!("RCPT TO:<{SUPPORT}>\r\n").into_bytes(),
                b"DATA\r\n".to_vec(),
                format!("{}.\r\n", mail()).into_bytes(),
            ];
            let mut is_refused = false;
            for command in commands {
                client_connection.try_send(&command).await.expect("the command is sent");
                let reply = client_connection.read_reply().await.expect("an answer");
                is_refused = reply.code() >= 400;
                if is_refused {
                    assert!(reply.is_permanent_failure(), "{name}: {reply}");
                    break;
                }
            }

            if is_refused {
                assert!(rig.has_received_nothing().await, "{name}");
                continue;
            }

            let received = only(rig.store.received(&rig.acme).await);
            assert!(received.helo.as_deref().is_none_or(|helo| helo.len() <= 255), "{name}");
            assert_eq!(received.envelope_from, received.envelope_from.to_lowercase(), "{name}");
            let sender = utf8_percent_encode(&received.envelope_from, NON_ALPHANUMERIC);
            let listed = client.get(&format!("{MESSAGES}?sender={sender}")).await.is_ok();
            assert_eq!(listed["items"].as_array().map(Vec::len), Some(1), "{name}");
            rig.delete_received(&received).await;
        }

        rig.logged_no_errors();
    }
}
