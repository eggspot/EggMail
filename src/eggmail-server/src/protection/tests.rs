use eggmail_storage::records::SenderRule;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{html_of, verdict_on_sender, with_subject_note};

fn rule(pattern: &str, is_trusted: bool) -> SenderRule {
    SenderRule {
        id: Uuid::nil(),
        tenant_id: Uuid::nil(),
        mailbox_id: None,
        pattern: pattern.to_owned(),
        is_trusted,
        created_at: OffsetDateTime::UNIX_EPOCH,
    }
}

#[test]
fn a_sender_is_known_by_the_address_or_the_domain() {
    let rules = [rule("spam.example", false), rule("friend@spam.example", true), rule("@loud.example", false)];
    for (sender, expected) in [
        ("x@spam.example", Some(false)),
        ("x@mail.spam.example", Some(false)),
        ("Friend@Spam.example", Some(true)),
        ("x@loud.example", Some(false)),
        ("x@notspam.example", None),
        ("", None),
    ] {
        assert_eq!(verdict_on_sender(&rules, sender, None), expected, "{sender}");
    }

    assert_eq!(verdict_on_sender(&rules, "bounce@mailer.example", Some("x@loud.example")), Some(false));
}

#[test]
fn a_note_is_added_to_the_subject_once() {
    let raw = b"Subject: =?utf-8?B?SMOzYSDEkcahbg==?=\r\nFrom: a@b.example\r\n\r\nHi\r\n".as_slice().into();
    let edited = with_subject_note(&raw, "[EXTERNAL]").expect("edited");
    let headers = eggmail_mime::HeaderList::parse(&edited);
    let subject = headers.first_value(eggmail_mime::HeaderId::Subject).expect("a subject").into_owned();
    assert_eq!(eggmail_mime::encoded_words::decode(&subject), "[EXTERNAL] Hóa đơn");
    assert_eq!(with_subject_note(&edited, "[EXTERNAL]"), None);
}

#[test]
fn a_text_never_becomes_markup() {
    assert_eq!(html_of("<b>a</b>\nb & c\n"), "<div style=\"margin:12px 0\">&lt;b&gt;a&lt;/b&gt;<br>b &amp; c</div>");
}
