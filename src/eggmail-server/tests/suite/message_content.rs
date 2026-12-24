use eggmail_mime::{ExtractedContent, MimeMessage};
use eggmail_server::inbound::message_content::{MAX_HEADERS, ReadableMessage, download_name};

use crate::intake_rig::crlf;

const MIXED: &str = "From: a@x.test\nMIME-Version: 1.0\nContent-Type: multipart/mixed; boundary=m\n\n";

fn read(raw: &[u8], max_body_bytes: usize) -> ReadableMessage<'_> {
    ReadableMessage::of(&MimeMessage::parse(raw), max_body_bytes)
}

fn value_shown_for(value: &str) -> String {
    let raw = format!("From: a@sender.test\r\nX-Test: {value}\r\n\r\nbody\r\n");
    let message = read(raw.as_bytes(), 1024);
    message.first_value("x-test").expect("the header is listed").to_owned()
}

#[test]
fn bodies_and_attachments_are_the_ones_the_history_records() {
    let messages = [
        format!(
            "{MIXED}--m\nContent-Type: multipart/alternative; boundary=a\n\n--a\nContent-Type: text/plain\n\nplain\n\
             --a\nContent-Type: text/html\n\n<b>html</b>\n--a--\n--m\nContent-Type: application/pdf; name=\"a.pdf\"\n\
             Content-Disposition: attachment; filename=\"a.pdf\"\nContent-Transfer-Encoding: base64\n\nUERG\n\
             --m\nContent-Type: image/png\nContent-ID: <logo@x>\nContent-Transfer-Encoding: base64\n\niVBO\n--m--\n"
        ),
        format!(
            "{MIXED}--m\nContent-Type: text/plain\n\nfirst\n--m\nContent-Type: text/plain; name=note.txt\n\
             Content-Disposition: attachment; filename=note.txt\n\nsecond\n\
             --m\nContent-Type: text/plain\n\nthird\n--m--\n"
        ),
        format!(
            "{MIXED}--m\nContent-Type: text/plain\nContent-Disposition: attachment; filename=log.txt\n\nlogs\n\
             --m\nContent-Type: text/html\n\n<p>hi</p>\n--m--\n"
        ),
        "From: a@x.test\nSubject: Plain\n\njust text\n".to_owned(),
        format!(
            "{MIXED}--m\nContent-Type: message/rfc822\n\nFrom: b@y.test\nSubject: inner\n\ninner body\n\
             --m\n\nno headers at all\n--m--\n"
        ),
        "From: a@x.test\nMIME-Version: 1.0\nContent-Type: text/html; charset=utf-8\n\n<p>only html</p>\n".to_owned(),
        format!(
            "{MIXED}--m\nContent-Type: multipart/mixed; boundary=n\n\n--n\nContent-Type: application/zip; name=z.zip\n\
             Content-Disposition: attachment\n\nPK\n--n--\n--m\nContent-Type: text/plain\n\nbody\n"
        ),
    ];
    for message in messages {
        let raw = crlf(&message);
        let recorded = ExtractedContent::extract(&MimeMessage::parse(&raw), 1 << 20);
        let shown = read(&raw, 1 << 20);
        assert_eq!(shown.attachments, recorded.attachments, "{message}");
        assert_eq!((shown.text, shown.html), (recorded.text_body, recorded.html_body), "{message}");
    }
}

#[test]
fn headers_are_decoded_unfolded_and_bounded_in_number() {
    let mut raw = "Subject: =?UTF-8?B?w6RwZmVs?=\r\nX-Folded: one\r\n two\r\n\tthree\r\nFrom: a@x.test\r\n".to_owned();
    for number in 0..MAX_HEADERS + 50 {
        raw.push_str(&format!("X-Extra-{number}: v\r\n"));
    }

    raw.push_str("\r\nbody\r\n");
    let message = read(raw.as_bytes(), 1000);
    assert_eq!(message.headers.len(), MAX_HEADERS);
    assert_eq!((message.headers[0].name.as_str(), message.headers[0].value.as_str()), ("Subject", "äpfel"));
    assert_eq!(message.headers[1].value, "one two three");
}

#[test]
fn a_body_over_the_limit_is_cut_between_characters_and_flagged() {
    let raw = format!("Content-Type: text/plain; charset=utf-8\r\n\r\n{}\r\n", "é".repeat(5000));
    let message = read(raw.as_bytes(), 1001);
    assert!(message.is_truncated);
    assert_eq!(message.text.as_deref(), Some("é".repeat(500).as_str()));
}

#[test]
fn hostile_input_gives_fewer_fields_never_a_failure() {
    let hostile = [
        "",
        "\r\n\r\n",
        "not a message at all",
        "Content-Type: multipart/mixed; boundary=\"\r\n\r\n--\r\n",
        "Content-Type: multipart/mixed; boundary=a\r\n\r\n--a\r\nContent-Type: multipart/mixed; boundary=a\r\n\r\n\
         --a\r\n--a--\r\n",
    ];
    for raw in hostile {
        let message = read(raw.as_bytes(), 1000);
        assert!(message.headers.len() <= 1, "{raw:?}");
    }
}

#[test]
fn a_nul_in_a_body_is_removed() {
    let message = read(b"Subject: x\r\nContent-Type: text/plain\r\n\r\nab\0cd\r\n", 1000);
    assert_eq!(message.text.as_deref(), Some("abcd\r\n"));
}

#[test]
fn a_disguised_file_name_shows_its_real_ending() {
    let raw = crlf(&format!(
        "{MIXED}--m\nContent-Type: text/plain\n\nhi\n--m\nContent-Type: application/octet-stream\n\
         Content-Disposition: attachment; filename*=UTF-8''invoice%E2%80%AEgpj.exe\n\nx\n--m--\n"
    ));
    let message = read(&raw, 1024);
    assert_eq!(message.attachments[0].file_name.as_deref(), Some("invoicegpj.exe"));
}

#[test]
fn invisible_formatting_is_removed_from_header_values() {
    let invisible = [
        "\u{202e}",
        "\u{202a}\u{202b}\u{202c}\u{202d}",
        "\u{2066}\u{2067}\u{2068}\u{2069}",
        "\u{200b}\u{2060}\u{feff}",
        "\u{e0001}\u{e0068}\u{e0069}\u{e007f}",
        "\u{200e}\u{200f}\u{61c}",
        "\u{2028}\u{2029}",
    ];
    for hidden in invisible {
        assert_eq!(value_shown_for(&format!("a{hidden}b")), "ab", "{}", hidden.escape_unicode());
    }
}

#[test]
fn letters_joiners_and_soft_hyphens_of_any_script_are_kept() {
    let ordinary = [
        "plain \u{fc}\u{4e2d}\u{5d0}\u{627}",
        "\u{645}\u{6cc}\u{200c}\u{634}\u{648}\u{62f}",
        "\u{915}\u{94d}\u{200d}\u{937}",
        "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}",
        "hy\u{ad}phen",
    ];
    for value in ordinary {
        assert_eq!(value_shown_for(value), value);
    }
}

#[test]
fn a_download_name_is_one_safe_ascii_name() {
    let cases = [
        (Some("report.pdf"), "report.pdf"),
        (Some("../../etc/passwd"), "passwd"),
        (Some("C:\\Users\\bob\\evil.exe"), "evil.exe"),
        (Some("a\"b;c\r\nSet-Cookie: x=1.html"), "a_b_c__Set-Cookie_ x_1.html"),
        (Some("tab\tand\0nul.txt"), "tab_and_nul.txt"),
        (Some(".hidden"), "hidden"),
        (Some("däümlaut.txt"), "d__mlaut.txt"),
        (Some(""), "fallback"),
        (Some("   "), "fallback"),
        (Some("///"), "fallback"),
        (None, "fallback"),
    ];
    for (name, expected) in cases {
        assert_eq!(download_name(name, "fallback"), expected, "{name:?}");
    }

    assert_eq!(download_name(Some(&format!("{}.txt", "a".repeat(5000))), "x").len(), 100);
}
