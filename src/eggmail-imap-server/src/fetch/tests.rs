use eggmail_mime::MimeMessage;

use super::{part_range, partial_range, section};
use crate::command::{ContentItem, Partial, SectionText};

const MESSAGE: &str = "From: a@example.org\r\nSubject: Outer\r\nContent-Type: multipart/mixed; boundary=b\r\n\r\n\
    --b\r\nContent-Type: text/plain\r\n\r\nhello\r\n\
    --b\r\nContent-Type: message/rfc822\r\nX-Part: two\r\n\r\n\
    Subject: Inner\r\nTo: b@example.org\r\n\r\ninner text\r\n--b--\r\n";

fn read(part: &str, text: SectionText) -> Option<String> {
    let message = MimeMessage::parse(MESSAGE.as_bytes());
    let item =
        ContentItem { label: String::new(), part: part.to_owned(), text, partial: None, marks_as_seen: false };
    section(&message, &item).map(|content| String::from_utf8(content.into_owned()).expect("text"))
}

fn fields(names: &[&str], is_excluding: bool) -> SectionText {
    SectionText::Fields { names: names.iter().map(|name| (*name).to_owned()).collect(), is_excluding }
}

#[test]
fn each_section_is_the_bytes_of_the_message() {
    let outer_header = &MESSAGE[..MESSAGE.find("--b").expect("a part")];
    let cases = [
        ("", SectionText::Everything, Some(MESSAGE)),
        ("", SectionText::Header, Some(outer_header)),
        ("", SectionText::Text, Some(&MESSAGE[outer_header.len()..])),
        ("1", SectionText::Everything, Some("hello")),
        ("1", SectionText::MimeHeader, Some("Content-Type: text/plain\r\n\r\n")),
        ("1", SectionText::Header, None),
        ("1", SectionText::Text, None),
        ("2", SectionText::Everything, Some("Subject: Inner\r\nTo: b@example.org\r\n\r\ninner text")),
        ("2", SectionText::MimeHeader, Some("Content-Type: message/rfc822\r\nX-Part: two\r\n\r\n")),
        ("2", SectionText::Header, Some("Subject: Inner\r\nTo: b@example.org\r\n\r\n")),
        ("2", SectionText::Text, Some("inner text")),
        ("2.1", SectionText::Everything, Some("inner text")),
        ("2", fields(&["to"], false), Some("To: b@example.org\r\n\r\n")),
        ("3", SectionText::Everything, None),
        ("", fields(&["SUBJECT", "Date"], false), Some("Subject: Outer\r\n\r\n")),
        ("", fields(&["Subject", "Content-Type"], true), Some("From: a@example.org\r\n\r\n")),
        ("", fields(&["Date"], false), Some("\r\n")),
    ];
    for (part, text, expected) in cases {
        assert_eq!(read(part, text.clone()).as_deref(), expected, "{part:?} {text:?}");
    }
}

#[test]
fn a_part_is_found_again_by_its_place() {
    let message = MimeMessage::parse(MESSAGE.as_bytes());
    for (part, expected) in [("1", "hello"), ("2.1", "inner text")] {
        assert_eq!(&MESSAGE[part_range(&message, part).expect("a part")], expected);
    }

    assert_eq!(part_range(&message, "4"), None);
}

#[test]
fn a_piece_never_reaches_past_the_end() {
    let piece = |start, length| Some(Partial { start, length });
    let cases = [
        (None, 0..10),
        (piece(0, 4), 0..4),
        (piece(8, 4), 8..10),
        (piece(10, 4), 10..10),
        (piece(99, 4), 10..10),
        (piece(1, u32::MAX), 1..10),
    ];
    for (partial, expected) in cases {
        assert_eq!(partial_range(10, partial), expected);
    }
}
