use eggmail_dkim::Canonicalization::{self, Relaxed, Simple};
use eggmail_dkim::canonicalization::LineEnding;
use eggmail_dkim::hashing::BodyHash;
use eggmail_testkit::Random;

use crate::reference;

fn header(field: &str, canonicalization: Canonicalization) -> String {
    header_ending_with(field, canonicalization, LineEnding::Crlf)
}

fn header_ending_with(field: &str, canonicalization: Canonicalization, line_ending: LineEnding) -> String {
    let mut output = Vec::new();
    canonicalization.write_header(field.as_bytes(), line_ending, &mut output);
    String::from_utf8(output).expect("canonicalization keeps the text valid")
}

fn body(text: &str, canonicalization: Canonicalization) -> String {
    let mut output = Vec::new();
    canonicalization.write_body(text.as_bytes(), &mut output);
    String::from_utf8(output).expect("canonicalization keeps the text valid")
}

fn hash(text: &str, canonicalization: Canonicalization, limit: Option<u64>) -> (String, u64) {
    let hash = BodyHash::of(text.as_bytes(), canonicalization, limit);
    let digest = base64::Engine::encode(&base64::engine::general_purpose::STANDARD, hash.digest);
    (digest, hash.canonical_length)
}

#[test]
fn the_example_of_rfc_6376_section_3_4_5_is_reproduced() {
    let text = " C \r\nD \t E\r\n\r\n\r\n";

    assert_eq!(header("A: X\r\n", Relaxed), "a:X\r\n");
    assert_eq!(header("B : Y\t\r\n\tZ  \r\n", Relaxed), "b:Y Z\r\n");
    assert_eq!(header("A: X\r\n", Simple), "A: X\r\n");
    assert_eq!(header("B : Y\t\r\n\tZ  \r\n", Simple), "B : Y\t\r\n\tZ  \r\n");
    assert_eq!(body(text, Relaxed), " C\r\nD E\r\n");
    assert_eq!(body(text, Simple), " C \r\nD \t E\r\n");
}

#[test]
fn relaxed_headers_are_unfolded_lower_cased_and_trimmed() {
    let cases = [
        ("Subject: Hello   World  \r\n", "subject:Hello World\r\n"),
        ("SuBjEcT:x\r\n", "subject:x\r\n"),
        ("Subject: line1\r\n line2\r\n\tline3\r\n", "subject:line1 line2 line3\r\n"),
        ("X-Empty:\r\n", "x-empty:\r\n"),
        ("X-Empty:   \r\n", "x-empty:\r\n"),
        ("X-Empty: \r\n \r\n\t\r\n", "x-empty:\r\n"),
        ("X:\r\n abc\r\n", "x:abc\r\n"),
        ("X: a\tb\r\n", "x:a b\r\n"),
        ("X: a \t \t b\r\n", "x:a b\r\n"),
        ("X   :   a\r\n", "x:a\r\n"),
        ("X: a  \r\n  \r\n b\r\n", "x:a b\r\n"),
        ("X: trailing   ", "x:trailing\r\n"),
        ("Message-ID: <a@b>\r\n", "message-id:<a@b>\r\n"),
        ("X: a:b : c\r\n", "x:a:b : c\r\n"),
    ];

    for (field, expected) in cases {
        assert_eq!(header(field, Relaxed), expected, "{field:?}");
        assert_eq!(reference::header(field, Relaxed), expected, "{field:?}");
    }
}

#[test]
fn a_header_ends_with_a_line_break_only_on_request() {
    assert_eq!(header("X: a", Simple), "X: a\r\n");
    assert_eq!(header_ending_with("X: a", Simple, LineEnding::None), "X: a");
    assert_eq!(header_ending_with("X: a\r\n", Relaxed, LineEnding::None), "x:a");
}

#[test]
fn a_line_without_a_colon_is_canonicalized_as_a_name() {
    assert_eq!(header("No Colon  \r\n", Relaxed), "no colon:\r\n");
}

#[test]
fn bodies_lose_trailing_blank_lines_and_gain_a_final_line_break() {
    let cases = [
        ("", "\r\n", ""),
        ("\r\n", "\r\n", ""),
        ("\r\n\r\n\r\n", "\r\n", ""),
        ("abc", "abc\r\n", "abc\r\n"),
        ("abc\r\n", "abc\r\n", "abc\r\n"),
        ("abc\r\n\r\n\r\n", "abc\r\n", "abc\r\n"),
        ("abc\r\n\r\ndef\r\n\r\n", "abc\r\n\r\ndef\r\n", "abc\r\n\r\ndef\r\n"),
        ("\r\nabc\r\n", "\r\nabc\r\n", "\r\nabc\r\n"),
        (" abc \r\n", " abc \r\n", " abc\r\n"),
        ("a  b\t\tc\r\n", "a  b\t\tc\r\n", "a b c\r\n"),
        ("abc   ", "abc   \r\n", "abc\r\n"),
        ("abc\r\n   \r\n", "abc\r\n   \r\n", "abc\r\n"),
        ("   \r\n", "   \r\n", ""),
        ("   ", "   \r\n", ""),
        ("\t", "\t\r\n", ""),
        ("a\r\n \r\n\r\n", "a\r\n \r\n", "a\r\n"),
        (" \t a \t \r\n", " \t a \t \r\n", " a\r\n"),
    ];

    for (text, simple, relaxed) in cases {
        assert_eq!(body(text, Simple), simple, "{text:?}");
        assert_eq!(body(text, Relaxed), relaxed, "{text:?}");
        assert_eq!(reference::body(text, Simple), simple, "{text:?}");
        assert_eq!(reference::body(text, Relaxed), relaxed, "{text:?}");
    }
}

#[test]
fn published_body_hashes_are_reproduced() {
    let text = "Hi.\r\n\r\nWe lost the game. Are you hungry yet?\r\n\r\nJoe.\r\n";

    for canonicalization in [Simple, Relaxed] {
        let expected = "2jUSOH9NhtVGCQWNr9BrIAPreKQjO6Sn7XIkfJVOzv8=".to_owned();
        assert_eq!(hash(text, canonicalization, None), (expected, text.len() as u64));
    }

    assert_eq!(hash("", Relaxed, None).0, "47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=");
    assert_eq!(hash("", Simple, None).0, "frcCV1k9oG9oKj3dpUqdJg1PxRT2RSN/XKdLCPjaYaY=");
}

#[test]
fn a_length_limit_cuts_the_hashed_text_and_still_counts_the_whole_body() {
    let text = "abcdef\r\nghijkl\r\n";

    for (limit, covered) in [(4, "abcd"), (0, ""), (9, "abcdef\r\ng"), (100, text)] {
        let expected = reference::sha256_base64(covered.as_bytes());
        assert_eq!(hash(text, Relaxed, Some(limit)), (expected, text.len() as u64), "l={limit}");
    }
}

#[test]
fn random_bodies_match_the_reference() {
    let mut random = Random::new(20_261_012);
    let pieces = ["a", "bc", " ", "\t", "  ", "\r\n", "\r\n\r\n", " \r\n", "\t \r\n", "x y", "\r"];

    for round in 0..3000 {
        let count = random.below(60) + if round % 50 == 0 { 400 } else { 0 };
        let text: String = (0..count).map(|_| *random.pick(&pieces)).collect();
        for canonicalization in [Simple, Relaxed] {
            let expected = reference::body(&text, canonicalization);
            assert_eq!(body(&text, canonicalization), expected, "{text:?}");
            assert_eq!(hash(&text, canonicalization, None).0, reference::sha256_base64(expected.as_bytes()));
        }
    }
}

#[test]
fn random_headers_match_the_reference() {
    let mut random = Random::new(424_242);
    let blanks = ["", " ", "\t", "  ", " \t "];
    let words = ["a", "Hello", "x:y", "<id@host>", "\"q\"", "é"];

    for _ in 0..3000 {
        let name = *random.pick(&["Subject", "X-Weird-Name"]);
        let mut field = format!("{name}{}:{}", random.pick(&blanks), random.pick(&blanks));
        for _ in 0..random.below(8) {
            field.push_str(random.pick(&words));
            field.push_str(random.pick(&blanks));
            if random.chance(4) {
                field.push_str(random.pick(&["\r\n ", "\r\n\t"]));
            }
        }

        field.push_str("\r\n");
        for canonicalization in [Simple, Relaxed] {
            assert_eq!(
                header(&field, canonicalization),
                reference::header(&field, canonicalization),
                "{field:?}"
            );
        }
    }
}

#[test]
fn a_large_body_with_long_lines_matches_the_reference() {
    let mut text: String = (0..20_000).map(|line| format!("line {line}   with  spaces \t\r\n")).collect();
    text.push_str(&"z".repeat(5000));
    text.push_str(" \r\n\r\n\r\n");

    for canonicalization in [Simple, Relaxed] {
        let expected = reference::body(&text, canonicalization);
        let expected_hash = (reference::sha256_base64(expected.as_bytes()), expected.len() as u64);
        assert_eq!(hash(&text, canonicalization, None), expected_hash);
        assert_eq!(body(&text, canonicalization), expected);
    }
}
