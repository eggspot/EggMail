use eggmail_mime::downgrade::{EightBitDowngrade, downgrade_eight_bit};
use eggmail_mime::header_list::find_body_offset;
use eggmail_mime::inspection::{has_eight_bit_body, has_utf8_headers};
use eggmail_mime::{ContentTransferEncoding, HeaderId, MimeLimits, MimePart};
use eggmail_testkit::Random;

use crate::support::{SIMPLE_MESSAGE, crlf, parse, text_of, type_tree, with_body};

const HEAD: &str = "From: a@example.com\nMIME-Version: 1.0\n";

fn downgrade(raw: &[u8]) -> EightBitDowngrade {
    downgrade_eight_bit(raw, &MimeLimits::default())
}

fn downgraded(raw: &[u8]) -> Vec<u8> {
    match downgrade(raw) {
        EightBitDowngrade::Downgraded(output) => output,
        other => panic!("not downgraded: {other:?}"),
    }
}

fn refusal(raw: &[u8]) -> String {
    match downgrade(raw) {
        EightBitDowngrade::Impossible(reason) => reason,
        other => panic!("not refused: {other:?}"),
    }
}

fn assert_same_content(before: &MimePart<'_>, after: &MimePart<'_>) {
    assert_eq!(before.children().len(), after.children().len());
    before.children().iter().zip(after.children()).for_each(|(a, b)| assert_same_content(a, b));
    if before.children().is_empty() {
        assert_eq!(before.decoded_body(), after.decoded_body());
        assert_eq!(before.content_type(), after.content_type());
        assert_eq!(before.file_name(), after.file_name());
    }
}

fn downgraded_faithfully(raw: &[u8]) -> String {
    let output = downgraded(raw);
    assert!(output[find_body_offset(&output)..].is_ascii(), "the body must be 7-bit");
    let (before, after) = (parse(raw), parse(&output));
    assert_eq!(type_tree(before.root()), type_tree(after.root()));
    assert_same_content(before.root(), after.root());
    assert_eq!(before.headers().first_value(HeaderId::Subject), after.headers().first_value(HeaderId::Subject));
    assert_eq!(downgrade(&output), EightBitDowngrade::NotNeeded);
    text_of(&output)
}

#[test]
fn an_ascii_body_needs_no_downgrade() {
    assert_eq!(downgrade(&crlf(SIMPLE_MESSAGE)), EightBitDowngrade::NotNeeded);
}

#[test]
fn mostly_ascii_text_becomes_quoted_printable() {
    let raw = crlf(&format!(
        "{HEAD}Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\n\
         Café crème brûlée, a rather longer line of plain text so that most of it is ASCII.\nSecond line\n"
    ));
    let output = downgraded_faithfully(&raw);
    assert!(output.contains("Content-Transfer-Encoding: quoted-printable\r\n") && !output.contains("8bit"));
    assert!(output.contains("Caf=C3=A9 cr=C3=A8me"));
}

#[test]
fn mostly_non_ascii_text_becomes_base64() {
    let raw = crlf(&format!(
        "{HEAD}Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\n\
         世界你好，这是一段很长的中文文本。\n"
    ));
    assert!(downgraded_faithfully(&raw).contains("Content-Transfer-Encoding: base64\r\n"));
}

#[test]
fn a_body_labelled_7bit_that_holds_8bit_bytes_is_encoded_too() {
    let raw = crlf(&format!(
        "{HEAD}Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 7bit\n\nGrüße aus München\n"
    ));
    downgraded_faithfully(&raw);
}

#[test]
fn a_binary_attachment_becomes_base64() {
    let payload = Random::new(5).bytes(300);
    let head = "From: a@example.com\r\nMIME-Version: 1.0\r\nContent-Type: application/octet-stream\r\n\
                Content-Transfer-Encoding: binary\r\n\r\n";
    let output = downgraded(&with_body(head, &payload));
    let message = parse(&output);
    assert_eq!(message.root().transfer_encoding(), ContentTransferEncoding::Base64);
    assert_eq!(*message.root().decoded_body(), *payload);
}

#[test]
fn a_message_without_mime_headers_gets_them_and_the_utf8_charset() {
    let body = "Grüße aus München, a longer line with mostly plain ASCII text around it.\r\n";
    let output = downgraded(&with_body("From: a@example.com\r\nSubject: old style\r\n\r\n", body.as_bytes()));
    let text = text_of(&output);
    assert!(text.contains(
        "MIME-Version: 1.0\r\nContent-Type: text/plain; charset=utf-8\r\n\
         Content-Transfer-Encoding: quoted-printable\r\n\r\n"
    ));
    assert_eq!(parse(&output).root().text(1000).text, body);
}

#[test]
fn no_charset_is_guessed_for_a_body_that_is_not_utf8() {
    let output = text_of(&downgraded(b"From: a@example.com\r\n\r\ncaf\xE9\r\n"));
    assert!(!output.contains("Content-Type"));
    assert!(output.contains("caf=E9"));
}

#[test]
fn repeated_transfer_encoding_fields_become_one() {
    let raw = crlf(&format!(
        "{HEAD}Content-Transfer-Encoding: 8bit\nContent-Type: text/plain; charset=utf-8\n\
         Content-Transfer-Encoding: 8bit\n\nÜber\n"
    ));
    assert_eq!(text_of(&downgraded(&raw)).matches("Content-Transfer-Encoding:").count(), 1);
}

#[test]
fn utf8_headers_are_left_as_they_are() {
    let raw = crlf(
        "From: Jürgen <j@example.com>\nSubject: Grüße\nMIME-Version: 1.0\n\
         Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\nÄpfel\n",
    );
    let output = downgraded(&raw);
    assert!(text_of(&output).contains("Subject: Grüße\r\n"));
    assert!(has_utf8_headers(&output) && !has_eight_bit_body(&output));
}

#[test]
fn seven_bit_parts_and_delimiters_stay_byte_exact() {
    let html = "--=_alt\nContent-Type: text/html; charset=utf-8\nContent-Transfer-Encoding: base64\n\n\
                PHA+aHRtbCBib2R5PC9wPg==\n--=_alt--\n";
    let raw = crlf(&format!(
        "{HEAD}Content-Type: multipart/alternative; boundary=\"=_alt\"\n\nThis is a multi-part message.\n\
         --=_alt\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\nGrüße\n{html}"
    ));
    let output = downgraded_faithfully(&raw);
    assert!(output.starts_with(&text_of(&crlf(HEAD))));
    assert!(output.ends_with(&text_of(&crlf(html))));
}

#[test]
fn nested_multiparts_with_a_binary_attachment_keep_their_content() {
    let head = "From: a@example.com\r\nSubject: nested\r\nMIME-Version: 1.0\r\n\
        Content-Type: multipart/mixed; boundary=outer\r\n\r\n\
        --outer\r\nContent-Type: multipart/alternative; boundary=inner\r\n\r\n\
        --inner\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\nplain Grüße\r\n\
        --inner\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: 8bit\r\n\r\n<p>Grüße</p>\r\n\
        --inner--\r\n\
        --outer\r\nContent-Type: image/png\r\nContent-Transfer-Encoding: binary\r\n\
        Content-Disposition: attachment; filename=\"x.png\"\r\n\r\n";
    let mut raw = with_body(head, b"\x89PNG\r\n\x1A\n\0\0\0\rIHDR\xFF\xFE\x80\x81");
    raw.extend_from_slice(b"\r\n--outer--\r\n");
    downgraded_faithfully(&raw);
}

#[test]
fn an_embedded_message_is_downgraded_inside() {
    let raw = crlf(&format!(
        "{HEAD}Content-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/plain\n\nsee attached\n\
         --b\nContent-Type: message/rfc822\nContent-Transfer-Encoding: 8bit\n\n\
         From: inner@example.org\nSubject: inner\nMIME-Version: 1.0\nContent-Type: text/plain; charset=utf-8\n\
         Content-Transfer-Encoding: 8bit\n\ninner Grüße\n--b--\n"
    ));
    let output = downgraded_faithfully(&raw);
    assert!(output.contains("Content-Type: message/rfc822\r\nContent-Transfer-Encoding: 7bit\r\n"));
    assert!(output.contains("inner Gr=C3=BC=C3=9Fe"));
}

#[test]
fn an_embedded_multipart_message_is_downgraded_inside() {
    let raw = crlf(&format!(
        "{HEAD}Content-Type: message/rfc822\n\nFrom: inner@example.org\nSubject: inner\nMIME-Version: 1.0\n\
         Content-Type: multipart/alternative; boundary=ib\n\n--ib\nContent-Type: text/plain; charset=utf-8\n\
         Content-Transfer-Encoding: 8bit\n\ninner Grüße\n--ib\nContent-Type: text/html\n\n<i>x</i>\n--ib--\n"
    ));
    downgraded_faithfully(&raw);
}

#[test]
fn an_embedded_message_without_mime_headers_gets_them() {
    let raw = crlf(&format!(
        "{HEAD}Content-Type: message/rfc822\n\nFrom: inner@example.org\nSubject: old style\n\n\
         inner Grüße aus München, mostly plain ASCII text around the umlauts here.\n"
    ));
    let output = downgraded(&raw);
    let message = parse(&output);
    let inner = &message.root().children()[0];
    assert!(inner.headers().contains(HeaderId::MimeVersion));
    assert_eq!(inner.transfer_encoding(), ContentTransferEncoding::QuotedPrintable);
    assert!(inner.text(1000).text.starts_with("inner Grüße aus München"));
}

#[test]
fn a_multipart_without_a_closing_delimiter_is_still_downgraded() {
    let part = "Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\n";
    let raw = crlf(&format!(
        "{HEAD}Content-Type: multipart/mixed; boundary=b\n\n--b\n{part}Grüße\n--b\n{part}cut off Gr"
    ));
    downgraded_faithfully(&raw);
}

#[test]
fn an_internationalized_message_part_is_encoded_as_a_whole() {
    let raw = crlf(&format!(
        "{HEAD}Content-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: message/global\n\
         Content-Transfer-Encoding: 8bit\n\nFrom: jürgen@example.org\nSubject: Grüße\n\nbody\n\
         --b\nContent-Type: message/global-delivery-status\nContent-Transfer-Encoding: 8bit\n\n\
         Reporting-MTA: dns; egg.test\n\nFinal-Recipient: utf-8; jürgen@example.org\n--b--\n"
    ));
    let output = downgraded(&raw);
    assert!(!has_eight_bit_body(&output));
    let expected = ["From: jürgen@example.org", "Final-Recipient: utf-8; jürgen@example.org"];
    for (part, line) in parse(&output).root().children().iter().zip(expected) {
        assert_eq!(part.transfer_encoding(), ContentTransferEncoding::QuotedPrintable);
        assert!(text_of(&part.decoded_body()).contains(line), "{line}");
    }
}

#[test]
fn what_cannot_be_downgraded_is_refused_with_a_reason() {
    let cases = [
        ("Content-Type: message/rfc822\n\nFrom: jürgen@example.org\n\nbody Grüße\n", "header"),
        (
            "Content-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/plain; name=\"Grüße.txt\"\n\
             Content-Transfer-Encoding: 8bit\n\nGrüße\n--b--\n",
            "header",
        ),
        (
            "Content-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: quoted-printable\n\nGrüße\n",
            "transfer encoding",
        ),
        (
            "Content-Type: multipart/mixed; boundary=b\n\nVorspann Grüße\n--b\n\nascii\n--b--\n",
            "preamble",
        ),
        ("Content-Type: multipart/mixed\n\nGrüße\n", "multipart structure"),
        (
            "Content-Type: multipart/mixed; boundary=b\n\n--b\n\
             Content-Type: message/external-body; access-type=anon-ftp\nContent-Transfer-Encoding: 8bit\n\n\
             Grüße\n--b--\n",
            "message/external-body",
        ),
    ];
    for (text, expected) in cases {
        let reason = refusal(&crlf(&format!("{HEAD}{text}")));
        assert!(reason.contains(expected), "{reason}");
    }
}

#[test]
fn a_reason_never_carries_control_or_reordering_characters_from_the_message() {
    let cases = [
        "Content-Type: multipart/mixed; boundary=b\n\n--b\nContent-Type: text/x\u{202E}gnp.exe\u{85}\n\
         Content-Transfer-Encoding: 8bit\n\nGrüße\n--b--\n",
        "Content-Type: message/x\u{85}\u{2066}y\n\nGrüße\n",
    ];
    for text in cases {
        let reason = refusal(&crlf(&format!("{HEAD}{text}")));
        assert!(!reason.contains(|c: char| c.is_control() || matches!(c, '\u{202E}' | '\u{2066}')), "{reason:?}");
        assert!(reason.contains('?'), "{reason}");
    }
}

#[test]
fn a_long_media_type_is_cut_in_the_reason() {
    let reason = refusal(&crlf(&format!("{HEAD}Content-Type: message/{}\n\nGrüße\n", "x".repeat(120))));
    assert!(reason.contains(&format!("{}...", "x".repeat(64))) && !reason.contains(&"x".repeat(65)), "{reason}");
}

#[test]
fn an_embedded_message_beyond_the_depth_limit_is_refused() {
    let raw = crlf(&format!(
        "{HEAD}{}Subject: x\nContent-Type: text/plain; charset=utf-8\nContent-Transfer-Encoding: 8bit\n\nGrüße\n",
        "Content-Type: message/rfc822\n\n".repeat(4)
    ));
    let shallow = MimeLimits { max_depth: 2, ..MimeLimits::default() };
    assert!(matches!(downgrade_eight_bit(&raw, &shallow), EightBitDowngrade::Impossible(_)));
}

#[test]
fn a_soft_line_break_cannot_forge_a_boundary() {
    let raw = crlf(&format!(
        "{HEAD}Content-Type: multipart/mixed; boundary=bnd\n\n--bnd\nContent-Type: text/plain; charset=utf-8\n\
         Content-Transfer-Encoding: 8bit\n\né{}--bnd\nsecond\n--bnd--\n",
        "x".repeat(69)
    ));
    let output = downgraded_faithfully(&raw);
    assert!(output.contains("=\r\n=2D-bnd"), "{output}");
}

fn random_entity(random: &mut Random, depth: usize, boundaries: &mut usize, enclosing: Option<&str>) -> Vec<u8> {
    let kind = if depth < 3 { random.below(5) } else { 3 + random.below(2) };
    match kind {
        0 | 1 => {
            *boundaries += 1;
            let boundary = format!("bnd{boundaries}x{}", random.below(1000));
            let subtype = random.pick(&["mixed", "alternative"]);
            let mut entity =
                format!("Content-Type: multipart/{subtype}; boundary=\"{boundary}\"\r\n\r\n").into_bytes();
            for _ in 0..random.in_range(1..4) {
                entity.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
                entity.extend(random_entity(random, depth + 1, boundaries, Some(&boundary)));
                entity.extend_from_slice(b"\r\n");
            }

            entity.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
            entity
        }
        2 => {
            let mut entity = b"Content-Type: message/rfc822\r\n\r\nFrom: inner@example.org\r\nSubject: inner\r\n\
                               MIME-Version: 1.0\r\n"
                .to_vec();
            entity.extend(random_entity(random, depth + 1, boundaries, enclosing));
            entity
        }
        3 => {
            let samples =
                ["Grüße aus München", "plain ascii only", "日本語のテキスト", "Ünïcödé with a trailing space ", "=3D"];
            let encoding = random.pick(&["8bit", "7bit"]);
            let mut entity = format!(
                "Content-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: {encoding}\r\n\r\n"
            );
            for _ in 0..random.in_range(1..5) {
                match enclosing {
                    Some(boundary) if random.chance(2) => {
                        let filler = "x".repeat(random.in_range(66..73));
                        entity.push_str(&format!("é{filler}--{boundary}--\r\n"));
                    }
                    _ => entity.push_str(&format!("{}\r\n", random.pick(&samples))),
                }
            }

            entity.into_bytes()
        }
        _ => {
            let length = random.in_range(1..200);
            let payload: Vec<u8> =
                random.bytes(length).into_iter().map(|b| if b == b'-' { 0x81 } else { b }).collect();
            with_body(
                "Content-Type: application/octet-stream\r\nContent-Transfer-Encoding: binary\r\n\r\n",
                &payload,
            )
        }
    }
}

#[test]
fn random_8bit_trees_keep_their_content() {
    let mut random = Random::new(12);
    for _ in 0..300 {
        let entity = random_entity(&mut random, 0, &mut 0, None);
        let raw = with_body("From: a@example.com\r\nSubject: random\r\nMIME-Version: 1.0\r\n", &entity);
        if downgrade(&raw) != EightBitDowngrade::NotNeeded {
            downgraded_faithfully(&raw);
        }
    }
}
