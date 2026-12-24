use eggmail_gateway::held_mail::{HeldEnvelope, HeldMail};
use serde_json::json;
use time::macros::datetime;
use uuid::uuid;

pub(crate) fn held(raw: &'static [u8]) -> HeldMail {
    HeldMail {
        envelope: HeldEnvelope {
            id: uuid!("0199e3a0-7c00-7000-8000-000000000001"),
            recipient: "anna+shop@example.com".to_owned(),
            sender: "\"new\\nline\"@example.net".to_owned(),
            received_at: datetime!(2026-10-12 12:30:00.250 UTC),
            is_spam: true,
            verdict: Some(json!({ "spf": "pass" })),
        },
        raw: raw.into(),
    }
}

#[test]
fn held_mail_comes_back_as_it_went() {
    for raw in [&b"Subject: Hello\r\n\r\nLine\nLine\r\n"[..], b"", b"\n", b"\x00\xff\n\n"] {
        let mail = held(raw);
        assert_eq!(HeldMail::parse(&mail.to_bytes().into()), Some(mail), "{raw:?}");
    }
}

#[test]
fn the_envelope_of_a_message_cut_short_is_still_read() {
    let mail = held(b"Subject: Hello\r\n\r\n0123456789");
    let mut bytes = mail.to_bytes();
    bytes.truncate(bytes.len() - 5);
    let cut = HeldMail::parse(&bytes.into()).expect("the envelope is whole");
    assert_eq!((cut.envelope, &cut.raw[..]), (mail.envelope, &b"Subject: Hello\r\n\r\n01234"[..]));
}

#[test]
fn an_envelope_may_say_more_than_this_server_knows() {
    let line = json!({
        "id": "0199e3a07c0070008000000000000001",
        "recipient": "anna@example.com",
        "sender": "",
        "receivedAt": "2026-10-12T12:30:00Z",
        "isSpam": false,
        "added": { "later": true },
    });
    let mail = HeldMail::parse(&format!("{line}\nraw").into()).expect("readable");
    assert_eq!((mail.envelope.sender.as_str(), mail.envelope.verdict), ("", None));
}

#[test]
fn anything_else_is_not_held_mail() {
    for bytes in [&b""[..], b"{}", b"{}\nraw", b"<html>\n</html>"] {
        assert_eq!(HeldMail::parse(&bytes.into()), None, "{bytes:?}");
    }
}
