use eggmail_mime::header_list::find_body_offset;
use eggmail_mime::{HeaderId, HeaderList, MimeAnomalies, MimeLimits};

use crate::support::{SIMPLE_MESSAGE, crlf, latin1};

#[test]
fn headers_and_body_are_split_without_copying() {
    let raw = crlf(SIMPLE_MESSAGE);
    let headers = HeaderList::parse(&raw);
    assert_eq!(headers.len(), 7);
    assert!(headers.has_separator());
    assert_eq!(headers.anomalies(), MimeAnomalies::NONE);
    assert_eq!(headers.body(), b"Hello world\r\n");
    assert_eq!(headers.body_offset(), raw.len() - 13);
    assert!(raw.as_ptr_range().contains(&headers.body().as_ptr()));
}

#[test]
fn order_and_raw_bytes_are_kept_folding_included() {
    let raw = crlf("Subject: first\n  second\n\tthird\nX-Dup: 1\nX-Dup: 2\n\nbody");
    let headers = HeaderList::parse(&raw);
    let fields: Vec<&[u8]> = headers.iter().map(|header| header.raw()).collect();
    assert_eq!(fields, [b"Subject: first\r\n  second\r\n\tthird".as_slice(), b"X-Dup: 1", b"X-Dup: 2"]);
    assert_eq!(headers[0].offset(), 0);
    assert_eq!(headers[0].length_with_line_ending(), headers[0].raw().len() + 2);
    assert_eq!(headers[1].offset(), headers[0].end());
}

#[test]
fn unfolding_removes_only_the_line_breaks() {
    let raw = crlf("Subject: first\n  second\n\tthird\n\n");
    let headers = HeaderList::parse(&raw);
    assert_eq!(*headers[0].unfolded_value_bytes(), *b" first  second\tthird");
    assert_eq!(headers[0].value(), "first  second\tthird");
}

#[test]
fn names_are_found_in_any_case() {
    let raw = crlf("fRoM: a@b.example\nCONTENT-type: text/plain\nX-Custom: 1\n\n");
    let headers = HeaderList::parse(&raw);
    let ids: Vec<HeaderId> = headers.iter().map(|header| header.id()).collect();
    assert_eq!(ids, [HeaderId::From, HeaderId::ContentType, HeaderId::Unknown]);
    assert_eq!(headers.first_named("from").map(|header| header.name()).as_deref(), Some("fRoM"));
    assert_eq!(headers.count_named("X-CUSTOM"), 1);
    assert!(headers.first_named("Nope").is_none());
    assert_eq!(headers.first_value(HeaderId::From).as_deref(), Some("a@b.example"));
}

#[test]
fn each_irregularity_is_noted() {
    let cases = [
        ("From: a@b\nSubject: x\n\nbody", MimeAnomalies::BARE_LF),
        ("From: a@b\r\nX: a\rb\r\n\r\nbody", MimeAnomalies::BARE_CR),
        ("From: a@b\r\nX: a\0b\r\n\r\nbody", MimeAnomalies::NUL_IN_HEADERS),
        ("From: a@b\r\nnot a header\r\n\r\nbody", MimeAnomalies::MISSING_COLON),
        ("From: a@b\r\nSubject: café\r\n\r\nbody", MimeAnomalies::NON_ASCII_HEADERS),
        ("From : a@b\r\n\r\nbody", MimeAnomalies::SPACE_BEFORE_COLON),
        ("From: a@b\r\nSubject: x", MimeAnomalies::NO_HEADER_BODY_SEPARATOR),
    ];
    for (text, expected) in cases {
        assert_eq!(HeaderList::parse(text.as_bytes()).anomalies(), expected, "{text:?}");
    }
}

#[test]
fn a_bare_cr_never_starts_a_new_header() {
    let headers = HeaderList::parse(b"Subject: hi\rBcc: evil@example.com\r\n\r\nbody");
    assert_eq!(headers.len(), 1);
    assert!(headers.first_named("Bcc").is_none());
    assert!(headers.anomalies().has_any(MimeAnomalies::BARE_CR));
}

#[test]
fn a_malformed_line_stays_in_the_list_without_a_name() {
    let raw = crlf("junk line without colon\nFrom: a@b.example\n\n");
    let headers = HeaderList::parse(&raw);
    assert_eq!(headers.len(), 2);
    assert!(headers[0].is_malformed());
    assert_eq!(headers[0].name(), "");
    assert_eq!(headers[0].raw(), b"junk line without colon");
    assert!(!headers[1].is_malformed());
}

#[test]
fn a_header_may_end_with_the_data() {
    let headers = HeaderList::parse(b"From: a@b");
    assert_eq!(headers.len(), 1);
    assert!(!headers.has_separator());
    assert_eq!(headers[0].length_with_line_ending(), 9);
    assert_eq!(headers.body_offset(), 9);
}

#[test]
fn input_without_headers_is_all_body() {
    assert!(HeaderList::parse(b"").is_empty());
    let headers = HeaderList::parse(b"\r\nbody only");
    assert!(headers.is_empty());
    assert_eq!(headers.body(), b"body only");
}

#[test]
fn the_header_count_limit_still_finds_the_body() {
    let fields: String = (0..10_000).map(|i| format!("X-H{i}: v\r\n")).collect();
    let raw = fields + "\r\nbody";
    let limits = MimeLimits { max_header_count: 100, ..MimeLimits::default() };
    let headers = HeaderList::parse_with(raw.as_bytes(), &limits);
    assert_eq!(headers.len(), 100);
    assert!(headers.anomalies().has_any(MimeAnomalies::TOO_MANY_HEADERS));
    assert_eq!(headers.body(), b"body");
    assert_eq!(HeaderList::parse(raw.as_bytes()).len(), 1000);
}

#[test]
fn the_header_size_limit_still_finds_the_body() {
    let raw = format!("X-Pad: {}\r\n", "v".repeat(100)).repeat(1000) + "\r\nbody";
    let limits = MimeLimits { max_header_bytes: 10_000, ..MimeLimits::default() };
    let headers = HeaderList::parse_with(raw.as_bytes(), &limits);
    assert!(headers.len() < 100);
    assert!(headers.anomalies().has_any(MimeAnomalies::HEADER_BLOCK_TOO_LARGE));
    assert_eq!(headers.body(), b"body");
}

#[test]
fn a_long_line_is_noted_and_a_huge_value_is_read_only_in_part() {
    let raw = format!("Subject: {}\r\n\r\n", "a".repeat(200_000));
    let headers = HeaderList::parse(raw.as_bytes());
    assert!(headers.anomalies().has_any(MimeAnomalies::HEADER_LINE_TOO_LONG));
    assert_eq!(headers[0].value_up_to(1000).len(), 999);
}

#[test]
fn eight_bit_values_are_read_as_utf8_or_else_as_windows_1252() {
    assert_eq!(HeaderList::parse("Subject: Grüße ☃\r\n\r\n".as_bytes())[0].value(), "Grüße ☃");
    assert_eq!(HeaderList::parse(&latin1("S: é\r\n\r\n"))[0].value(), "é");
}

#[test]
fn the_body_offset_alone_agrees_with_a_full_parse() {
    for text in [SIMPLE_MESSAGE, "A: b\n\nx", "A: b", "\n\nx", ""] {
        for raw in [crlf(text), text.as_bytes().to_vec()] {
            assert_eq!(find_body_offset(&raw), HeaderList::parse(&raw).body_offset(), "{text:?}");
        }
    }
}

#[test]
fn a_line_of_blanks_continues_the_header() {
    let headers = HeaderList::parse(b"Subject: a\r\n \r\nX: b\r\n\r\nbody");
    assert_eq!(headers.len(), 2);
    assert_eq!(headers.body(), b"body");
}
