use std::borrow::Cow;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_mime::content::{DEFAULT_MAX_STORED_BODY_BYTES, MAX_SUBJECT_CHARS};
use eggmail_mime::{AttachmentInfo, ExtractedContent, MessageParts, MimeLimits, MimeMessage};

use crate::support::{SIMPLE_MESSAGE, crlf, multipart, parse, with_body};

fn extract_up_to(raw: &[u8], max_body_bytes: usize) -> ExtractedContent<'_> {
    ExtractedContent::extract(&parse(raw), max_body_bytes)
}

fn extract(raw: &[u8]) -> ExtractedContent<'_> {
    extract_up_to(raw, DEFAULT_MAX_STORED_BODY_BYTES)
}

#[test]
fn a_simple_text_message_has_a_subject_and_a_text_body() {
    let raw = crlf(SIMPLE_MESSAGE);
    let content = extract(&raw);
    assert_eq!(content.subject.as_deref(), Some("Hello"));
    assert_eq!(content.text_body.as_deref(), Some("Hello world\r\n"));
    assert_eq!(content.html_body, None);
    assert!(content.attachments.is_empty());
    assert!(!content.is_truncated());
}

#[test]
fn an_ordinary_utf8_body_is_borrowed_from_the_message() {
    let borrowed = [
        "Content-Type: text/plain; charset=utf-8\n\nplain\n",
        "Content-Type: text/plain; charset=UTF-8\nContent-Transfer-Encoding: 8bit\n\ncafé\n",
        "\nno header at all\n",
    ];
    let decoded = [
        "Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: base64\n\nQ2Fm\n",
        "Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: quoted-printable\n\ncaf=C3=A9\n",
        "Content-Type: text/plain; charset=utf-8\n\na\0b\n",
    ];
    for text in borrowed {
        assert!(matches!(extract(&crlf(text)).text_body, Some(Cow::Borrowed(_))), "{text}");
    }

    for text in decoded {
        assert!(matches!(extract(&crlf(text)).text_body, Some(Cow::Owned(_))), "{text}");
    }
}

#[test]
fn the_subject_is_decoded_and_kept_on_one_line() {
    let cases = [
        ("Subject: =?utf-8?Q?Caf=C3=A9?= =?utf-8?B?5LiW55WM?=\n\nx", Some("Café世界")),
        ("Subject: =?utf-8?Q?a=0D=0Ab?=\n\nx", Some("a b")),
        ("Subject: =?utf-8?Q?a=00b?=\n\nx", Some("a b")),
        ("Subject: one\nSubject: two\n\nx", Some("one")),
        ("Subject:\n\nx", Some("")),
        ("From: a@b.example\n\nx", None),
    ];
    for (text, subject) in cases {
        assert_eq!(extract(&crlf(text)).subject.as_deref(), subject, "{text}");
    }
}

#[test]
fn a_long_subject_is_cut() {
    let raw = crlf(&format!("Subject: {}\n\nx", "a".repeat(5000)));
    let content = extract(&raw);
    assert_eq!(content.subject.as_ref().map(String::len), Some(MAX_SUBJECT_CHARS));
    assert!(content.subject_truncated);
    assert!(content.is_truncated());
}

#[test]
fn an_alternative_gives_both_bodies() {
    let raw = crlf(
        "Subject: s\nContent-Type: multipart/alternative; boundary=B\n\n\
         --B\nContent-Type: text/plain; charset=utf-8\n\nplain é\n\
         --B\nContent-Type: text/html; charset=utf-8\nContent-Transfer-Encoding: quoted-printable\n\n\
         <p>html =C3=A9</p>\n--B--\n",
    );
    let content = extract(&raw);
    assert_eq!(content.text_body.as_deref(), Some("plain é"));
    assert_eq!(content.html_body.as_deref(), Some("<p>html é</p>"));
    assert!(content.attachments.is_empty());
}

#[test]
fn attachments_and_inline_images_are_listed_with_their_decoded_size() {
    let pdf = STANDARD.encode(vec![0; 3000]);
    let raw = crlf(&format!(
        "Content-Type: multipart/mixed; boundary=M\n\n\
         --M\nContent-Type: multipart/related; boundary=R\n\n\
         --R\nContent-Type: text/html\n\n<img src=\"cid:logo\">\n\
         --R\nContent-Type: image/png\nContent-ID: <logo>\nContent-Disposition: inline; filename=logo.png\n\
         Content-Transfer-Encoding: base64\n\nAAAA\n--R--\n\
         --M\nContent-Type: application/pdf; name=\"report.pdf\"\n\
         Content-Disposition: attachment; filename=\"report.pdf\"\nContent-Transfer-Encoding: base64\n\n{pdf}\n--M--\n"
    ));
    let content = extract(&raw);
    assert_eq!(content.text_body, None);
    assert_eq!(content.html_body.as_deref(), Some("<img src=\"cid:logo\">"));
    let logo = AttachmentInfo {
        file_name: Some("logo.png".to_owned()),
        content_type: "image/png".to_owned(),
        size: 3,
        content_id: Some("logo".to_owned()),
        is_inline: true,
    };
    let report = AttachmentInfo {
        file_name: Some("report.pdf".to_owned()),
        content_type: "application/pdf".to_owned(),
        size: 3000,
        content_id: None,
        is_inline: false,
    };
    assert_eq!(content.attachments, [logo, report]);
}

#[test]
fn only_the_first_text_and_html_parts_are_the_bodies() {
    let raw = crlf(&multipart(
        "M",
        &[
            "Content-Type: text/plain\n\nfirst",
            "Content-Type: text/plain\n\nsecond",
            "Content-Type: text/html\n\n<i>h1</i>",
            "Content-Type: text/html\n\n<i>h2</i>",
        ],
    ));
    let content = extract(&raw);
    assert_eq!(content.text_body.as_deref(), Some("first"));
    assert_eq!(content.html_body.as_deref(), Some("<i>h1</i>"));
    let types: Vec<_> = content.attachments.iter().map(|a| a.content_type.as_str()).collect();
    assert_eq!(types, ["text/plain", "text/html"]);
}

#[test]
fn a_text_part_marked_as_an_attachment_is_not_the_body() {
    let raw = crlf(&multipart(
        "M",
        &[
            "Content-Type: text/plain\nContent-Disposition: attachment; filename=n.txt\n\nattached",
            "Content-Type: text/plain\n\nbody",
        ],
    ));
    let content = extract(&raw);
    assert_eq!(content.text_body.as_deref(), Some("body"));
    assert_eq!(content.attachments.len(), 1);
    assert_eq!(content.attachments[0].file_name.as_deref(), Some("n.txt"));
    assert_eq!(content.attachments[0].size, 8);
}

#[test]
fn an_embedded_message_is_an_attachment_whose_text_is_not_the_body() {
    let raw = crlf(&multipart(
        "M",
        &[
            "Content-Type: message/rfc822\n\nSubject: inner\nContent-Type: text/plain\n\ninner text",
            "Content-Type: text/plain\n\nbody",
        ],
    ));
    let content = extract(&raw);
    assert_eq!(content.text_body.as_deref(), Some("body"));
    assert_eq!(content.attachments.len(), 1);
    assert_eq!(content.attachments[0].content_type, "message/rfc822");
}

#[test]
fn a_message_that_is_only_a_file_is_one_attachment() {
    let raw = crlf("Content-Type: application/pdf\nContent-Transfer-Encoding: base64\n\nAAAA\n");
    let content = extract(&raw);
    assert_eq!(content.text_body, None);
    assert_eq!(content.attachments.len(), 1);
    assert_eq!(content.attachments[0].size, 3);
}

#[test]
fn a_long_body_is_cut_on_a_character_boundary() {
    let raw = crlf(&format!("Content-Type: text/plain; charset=utf-8\n\n{}", "é世".repeat(10_000)));
    let content = extract_up_to(&raw, 1000);
    let text = content.text_body.as_deref().unwrap_or_default();
    assert!(content.text_truncated);
    assert!((991..=1000).contains(&text.len()), "{}", text.len());
    assert!(text.starts_with("é世"));
    assert!(!text.contains(char::REPLACEMENT_CHARACTER));
}

#[test]
fn a_latin1_body_that_grows_in_utf8_still_fits_the_limit() {
    let raw = with_body("Content-Type: text/plain; charset=iso-8859-1\r\n\r\n", &[0xE9; 1000]);
    let content = extract_up_to(&raw, 1000);
    assert!(content.text_truncated);
    assert_eq!(content.text_body.as_ref().map(|text| text.len()), Some(1000));
}

#[test]
fn a_body_of_exactly_the_limit_is_whole() {
    let raw = crlf(&format!("Content-Type: text/plain\n\n{}", "a".repeat(100)));
    let content = extract_up_to(&raw, 100);
    assert!(!content.is_truncated());
    assert_eq!(content.text_body.as_ref().map(|text| text.len()), Some(100));
}

#[test]
fn a_limit_of_zero_stores_an_empty_cut_body() {
    let raw = crlf("Content-Type: text/plain\n\nabc");
    let content = extract_up_to(&raw, 0);
    assert_eq!(content.text_body.as_deref(), Some(""));
    assert!(content.text_truncated);
}

#[test]
fn nul_characters_are_removed_from_the_stored_text() {
    assert_eq!(extract(b"Content-Type: text/plain\r\n\r\na\0b").text_body.as_deref(), Some("ab"));
}

#[test]
fn control_characters_of_a_file_name_become_one_space() {
    let raw = crlf(
        "Content-Type: application/zip\n\
         Content-Disposition: attachment; filename*=utf-8''evil%0D%0Aname%00.zip\n\nx",
    );
    assert_eq!(extract(&raw).attachments[0].file_name.as_deref(), Some("evil name .zip"));
}

#[test]
fn bodies_in_other_charsets_are_stored_as_utf8() {
    let cases: [(&str, &[u8], &str); 6] = [
        ("Content-Type: text/plain; charset=utf-8", b"c\xC3(", "c\u{FFFD}("),
        ("X-No-Type: 1", b"c\xE9", "cé"),
        ("Content-Type: text/plain; charset=x-unknown", "café".as_bytes(), "café"),
        ("Content-Type: text/plain; charset=us-ascii", "café".as_bytes(), "café"),
        ("Content-Type: text/plain; charset=koi8-r", b"\xD0\xD2\xC9", "при"),
        ("Content-Type: text/plain; charset=shift_jis", b"\x93\xFA\x96\x7B", "日本"),
    ];
    for (header, body, expected) in cases {
        let raw = with_body(&format!("{header}\r\n\r\n"), body);
        assert_eq!(extract(&raw).text_body.as_deref(), Some(expected), "{header}");
    }
}

#[test]
fn the_limits_the_message_was_parsed_with_apply() {
    let raw = crlf("Subject: s\nContent-Type: text/html\n\nbody\n");
    let one_header = MimeLimits { max_header_count: 1, ..MimeLimits::default() };
    let content = ExtractedContent::extract(&MimeMessage::parse_with(&raw, &one_header), 4096);
    assert_eq!(content.subject.as_deref(), Some("s"));
    assert_eq!(content.text_body.as_deref(), Some("body\r\n"));
    assert_eq!(content.html_body, None);
}

#[test]
fn the_parts_of_a_message_are_the_ones_its_content_lists() {
    let parts = [
        "Content-Type: text/plain\n\nfirst\n",
        "Content-Type: text/plain; name=note.txt\nContent-Disposition: attachment; filename=note.txt\n\nsecond\n",
        "Content-Type: text/plain\n\nthird\n",
        "Content-Type: message/rfc822\n\nFrom: b@y.test\nSubject: inner\n\ninner body\n",
        "Content-Type: application/octet-stream; name=d.bin\nContent-Transfer-Encoding: base64\n\nSGVsbG8gd29ybGQ=\n",
        "Content-Type: text/html\n\n<p>hi</p>\n",
    ];
    let raw = crlf(&multipart("m", &parts));
    let message = parse(&raw);
    let found = MessageParts::of(&message);
    let listed: Vec<AttachmentInfo> = found.attachments.iter().map(|part| AttachmentInfo::of(part)).collect();
    assert_eq!(listed, extract(&raw).attachments);
    let names: Vec<_> = listed.iter().map(|attachment| attachment.file_name.as_deref()).collect();
    assert_eq!(names, [Some("note.txt"), None, None, Some("d.bin")]);
    assert_eq!(listed[3].size, 11);
    assert_eq!(found.attachments[3].decoded_body().as_ref(), b"Hello world");
    assert_eq!(found.text.expect("a text body").decoded_body().trim_ascii(), b"first");
    assert_eq!(found.html.expect("an HTML body").decoded_body().trim_ascii(), b"<p>hi</p>");
}
