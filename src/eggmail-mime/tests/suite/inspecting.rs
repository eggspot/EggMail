use eggmail_mime::inspection::{
    contains_bare_cr, contains_bare_lf, has_eight_bit_body, has_utf8_headers, has_valid_utf8_headers, inspect,
};
use eggmail_mime::line_endings::{BareCr, needs_normalization, to_crlf};
use eggmail_testkit::Random;

use crate::support::{SIMPLE_MESSAGE, crlf, text_of};

#[test]
fn an_inspection_reports_what_the_bytes_hold() {
    let headers = "A: b\nC: café\r\n\r\n";
    let message = format!("{headers}body é\r\n{}\r\nx\ry\0", "x".repeat(300));
    let found = inspect(message.as_bytes());
    assert!(found.has_bare_lf && found.has_bare_cr && found.has_nul);
    assert!(found.has_non_ascii_headers && found.has_non_ascii_body && found.has_header_body_separator);
    assert_eq!((found.longest_header_line, found.longest_body_line), ("C: café".len(), 300));
    assert_eq!(found.header_length, headers.len());
}

#[test]
fn a_clean_message_has_nothing_to_report() {
    let found = inspect(&crlf(SIMPLE_MESSAGE));
    assert!(!found.has_bare_lf && !found.has_bare_cr && !found.has_nul);
    assert!(!found.has_non_ascii_headers && !found.has_non_ascii_body);
}

#[test]
fn a_message_may_be_empty_or_end_in_its_headers() {
    assert!(!inspect(b"").has_header_body_separator);
    let unterminated = inspect(b"A: b\r\nC: d");
    assert!(!unterminated.has_header_body_separator);
    assert_eq!(unterminated.longest_header_line, 4);
}

#[test]
fn bare_line_ends_are_told_apart_from_crlf() {
    let cases = [
        ("a\r\nb", false, false),
        ("a\nb", true, false),
        ("a\rb", false, true),
        ("a\r\n\nb", true, false),
        ("a\r", false, true),
        ("\n", true, false),
        ("\r\r\n", false, true),
        ("", false, false),
    ];
    for (text, bare_lf, bare_cr) in cases {
        let found = (contains_bare_lf(text.as_bytes()), contains_bare_cr(text.as_bytes()));
        assert_eq!(found, (bare_lf, bare_cr), "{text:?}");
    }
}

#[test]
fn line_ends_are_normalized_to_crlf() {
    let cases = [
        ("a\nb\n", "a\r\nb\r\n"),
        ("a\r\nb\r\n", "a\r\nb\r\n"),
        ("a\rb", "a\r\nb"),
        ("a\r\n\nb\r", "a\r\n\r\nb\r\n"),
        ("\n\n", "\r\n\r\n"),
        ("\r\r\n", "\r\n\r\n"),
        ("", ""),
        ("plain", "plain"),
    ];
    for (text, expected) in cases {
        assert_eq!(text_of(&to_crlf(text.as_bytes(), BareCr::ConvertToCrlf)), expected, "{text:?}");
    }
}

#[test]
fn a_bare_cr_can_be_kept_or_removed() {
    assert_eq!(*to_crlf(b"a\rb\nc", BareCr::Keep), *b"a\rb\r\nc");
    assert_eq!(*to_crlf(b"a\rb\nc", BareCr::Remove), *b"ab\r\nc");
    assert!(needs_normalization(b"a\rb", BareCr::Remove));
    assert!(!needs_normalization(b"a\rb", BareCr::Keep));
    assert!(!needs_normalization(b"a\r\nb", BareCr::ConvertToCrlf));
}

#[test]
fn normalized_text_has_no_bare_line_end_and_stays_as_it_is() {
    let mut random = Random::new(11);
    for _ in 0..500 {
        let length = random.below(200);
        let text = random.text("ab\r\n", length);
        let normalized = to_crlf(text.as_bytes(), BareCr::ConvertToCrlf);
        assert!(!contains_bare_lf(&normalized) && !contains_bare_cr(&normalized), "{text:?}");
        assert_eq!(to_crlf(&normalized, BareCr::ConvertToCrlf), normalized, "{text:?}");
    }
}

#[test]
fn eight_bit_headers_and_bodies_are_told_apart() {
    let ascii = crlf(SIMPLE_MESSAGE);
    assert!(!has_utf8_headers(&ascii) && !has_eight_bit_body(&ascii));
    let utf8 = "Subject: café\r\n\r\nplain".as_bytes();
    assert!(has_utf8_headers(utf8) && has_valid_utf8_headers(utf8) && !has_eight_bit_body(utf8));
    let latin1 = b"S: \xE9\r\n\r\n\xE9";
    assert!(has_utf8_headers(latin1) && !has_valid_utf8_headers(latin1) && has_eight_bit_body(latin1));
    assert!(!has_utf8_headers("S: x\r\n\r\né".as_bytes()));
}
