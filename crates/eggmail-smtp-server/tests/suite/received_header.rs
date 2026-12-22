use eggmail_mime::date;
use time::{Duration, OffsetDateTime};

use crate::support::{HOST_NAME, TestServer};

struct ReceivedHeader {
    lines: Vec<String>,
}

impl ReceivedHeader {
    fn read(text: &str) -> Self {
        let content = text.strip_suffix("\r\n").expect("a complete last line");
        let lines: Vec<String> = content.split("\r\n").map(str::to_owned).collect();
        assert!(lines[1..].iter().all(|line| line.starts_with('\t')), "{text:?}");
        Self { lines }
    }

    fn client_name(&self) -> &str {
        let rest = self.lines[0].strip_prefix("Received: from ").expect("a client");
        rest.strip_suffix(" ([127.0.0.1])").expect("the address of the client")
    }

    fn protocol_and_id(&self) -> (&str, &str) {
        let rest = self.lines[1].strip_prefix(&format!("\tby {HOST_NAME} with ")).expect("a server name");
        rest.trim_end_matches(';').split_once(" id ").expect("a protocol and an id")
    }

    fn recipient(&self) -> Option<&str> {
        self.lines.iter().find_map(|line| line.strip_prefix("\tfor <")?.strip_suffix(">;"))
    }

    fn date(&self) -> OffsetDateTime {
        date::parse(self.lines.last().expect("a date").trim_start()).expect("a valid date")
    }
}

#[tokio::test]
async fn the_header_says_who_sent_what_when_and_how() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.send_message("S: x\r\n\r\nb\r\n").await;
    client.command("EHLO second.test", 250).await;
    client.begin_message("a@b.example", &["one@example.com", "two@example.com"]).await;
    client.command("DATA", 354).await;
    client.send("S: x\r\n\r\nb\r\n.\r\n").await;
    client.expect(250).await;

    let messages = server.records.messages();
    let first = ReceivedHeader::read(&messages[0].received_header);
    let second = ReceivedHeader::read(&messages[1].received_header);
    assert_eq!((first.client_name(), second.client_name()), ("client.test", "second.test"));
    assert_eq!((first.recipient(), second.recipient()), (Some("b@example.org"), None));
    let (protocol, first_id) = first.protocol_and_id();
    assert_eq!(protocol, "ESMTP");
    assert!(first_id.len() == 16 && first_id.bytes().all(|byte| byte.is_ascii_hexdigit()));
    assert_ne!(first_id, second.protocol_and_id().1);
    assert!((OffsetDateTime::now_utc() - first.date()).abs() < Duration::minutes(5));
}

#[tokio::test]
async fn an_international_recipient_keeps_its_address() {
    let server = TestServer::start();
    let mut client = server.greeted("open").await;
    client.command("MAIL FROM:<sender@example.org> SMTPUTF8", 250).await;
    client.command("RCPT TO:<jürgen@example.com>", 250).await;
    client.command("DATA", 354).await;
    client.send("S: x\r\n\r\nb\r\n.\r\n").await;
    client.expect(250).await;
    let header = server.records.only_message().received_header;
    assert_eq!(ReceivedHeader::read(&header).recipient(), Some("jürgen@example.com"));
}

#[tokio::test]
async fn a_client_name_cannot_forge_a_hop() {
    let mut accepted_count = 0;
    for name in [
        "a by evil.example with ESMTP id FORGED",
        "a) by evil.example (",
        "a;by-evil.example",
        "a;\tby evil.example",
        "<evil@example.org>",
        "[1.2.3.4] ([9.9.9.9]) by evil.example",
        "a\u{1}b",
        "a\u{7f}b",
        "a\tb",
        "üñ.example",
        "\"quoted\"",
        "x",
    ] {
        let server = TestServer::start();
        let mut client = server.connect("open").await;
        client.expect(220).await;
        client.send(&format!("EHLO {name}\r\n")).await;
        let reply = client.read_reply().await.expect("a reply");
        if reply.code() != 250 {
            assert!(reply.is_permanent_failure(), "{name:?}");
            continue;
        }

        accepted_count += 1;
        client.send_message("S: x\r\n\r\nb\r\n").await;
        let text = server.records.only_message().received_header;
        let header = ReceivedHeader::read(&text);
        assert!(text.is_ascii(), "{text:?}");
        assert!(!header.client_name().contains([' ', '(', ')', '<', '>', ';']), "{text:?}");
        assert_eq!(text.matches("Received:").count(), 1);
        assert!(!header.lines[1..].concat().contains("evil"), "{text:?}");
    }

    assert!(accepted_count >= 2);
}
