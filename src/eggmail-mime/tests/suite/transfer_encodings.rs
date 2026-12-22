use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_mime::ContentTransferEncoding::{self, Base64, Binary, EightBit, QuotedPrintable, SevenBit, Unknown};
use eggmail_mime::MimeAnomalies;
use eggmail_mime::transfer_encoding::{
    Base64Decoder, DecodeResult, QuotedPrintableDecoder, append_base64, append_quoted_printable, choose_for_text,
    decode_to, decoded_length,
};
use eggmail_testkit::Random;

use crate::support::text_of;

fn decode_up_to(body: &[u8], encoding: ContentTransferEncoding, max_bytes: usize) -> (Vec<u8>, DecodeResult) {
    let mut decoded = Vec::new();
    let result = decode_to(body, encoding, max_bytes, &mut decoded);
    (decoded, result)
}

fn decode(body: &str, encoding: ContentTransferEncoding) -> (String, MimeAnomalies) {
    let (decoded, result) = decode_up_to(body.as_bytes(), encoding, usize::MAX);
    (text_of(&decoded), result.anomalies)
}

fn quoted_printable(data: &[u8]) -> String {
    let mut encoded = Vec::new();
    append_quoted_printable(&mut encoded, data);
    text_of(&encoded)
}

#[test]
fn base64_is_decoded_across_lines_and_blanks() {
    let cases = [
        ("", ""),
        ("Zg==", "f"),
        ("Zm8=", "fo"),
        ("Zm9v", "foo"),
        ("Zm9vYg==", "foob"),
        ("Zm9vYmE=", "fooba"),
        ("Zm9vYmFy", "foobar"),
        ("Zm9v\r\nYmFy\r\n", "foobar"),
        ("Zm9v YmFy", "foobar"),
        ("  Zm9vYmFy  \n", "foobar"),
        ("Zg==Zm9v", "ffoo"),
        ("Zg======", "f"),
    ];
    for (encoded, expected) in cases {
        assert_eq!(decode(encoded, Base64), (expected.to_owned(), MimeAnomalies::NONE), "{encoded}");
    }
}

#[test]
fn damaged_base64_gives_the_complete_bytes_and_is_noted() {
    let cases = [("Zm8", "fo"), ("Zg", "f"), ("Zm9vZ", "foo"), ("Zm9v!!!YmFy###", "foobar")];
    for (encoded, expected) in cases {
        assert_eq!(decode(encoded, Base64), (expected.to_owned(), MimeAnomalies::MALFORMED_BASE64), "{encoded}");
    }
}

#[test]
fn base64_never_decodes_to_more_than_three_quarters() {
    let mut random = Random::new(1);
    for _ in 0..200 {
        let length = random.below(300);
        let input = random.bytes(length);
        assert!(decode_up_to(&input, Base64, usize::MAX).0.len() <= input.len() * 3 / 4 + 2);
    }
}

#[test]
fn the_size_of_the_chunks_does_not_change_what_is_decoded() {
    let data = Random::new(2).bytes(1000);
    let mut base64 = Vec::new();
    append_base64(&mut base64, &data);
    for step in (1..200).step_by(7) {
        let mut decoder = Base64Decoder::default();
        let mut decoded = Vec::new();
        base64.chunks(step).for_each(|chunk| decoder.decode(chunk, &mut decoded));
        decoder.finish(&mut decoded);
        assert_eq!(decoded, data, "chunks of {step}");
    }

    let quoted = b"Caf=C3=A9 =\r\nmenu   \r\nline=3D2 =4\r\nx=\r\ny =  \t\r\nend=";
    let whole = decode_up_to(quoted, QuotedPrintable, usize::MAX).0;
    for step in 1..=quoted.len() {
        let mut decoder = QuotedPrintableDecoder::default();
        let mut decoded = Vec::new();
        quoted.chunks(step).for_each(|chunk| decoder.decode(chunk, &mut decoded));
        decoder.finish(&mut decoded);
        assert_eq!(decoded, whole, "chunks of {step}");
    }
}

#[test]
fn quoted_printable_is_decoded() {
    let cases = [
        ("plain", "plain"),
        ("caf=C3=A9", "café"),
        ("caf=c3=a9", "café"),
        ("a=3Db", "a=b"),
        ("long =\r\nline", "long line"),
        ("long =\nline", "long line"),
        ("trailing   \r\nnext", "trailing\r\nnext"),
        ("trailing \t \nnext", "trailing\nnext"),
        ("keep  inner  spaces", "keep  inner  spaces"),
        ("tab\there", "tab\there"),
        ("end   ", "end"),
    ];
    for (encoded, expected) in cases {
        assert_eq!(decode(encoded, QuotedPrintable), (expected.to_owned(), MimeAnomalies::NONE), "{encoded:?}");
    }
}

#[test]
fn malformed_escapes_are_kept_as_text_and_noted() {
    let cases =
        [("a=ZZb", "a=ZZb"), ("a=Zb", "a=Zb"), ("a=4", "a=4"), ("a=", "a="), ("a= b", "a= b"), ("a==41", "a=A")];
    for (encoded, expected) in cases {
        let noted = MimeAnomalies::MALFORMED_QUOTED_PRINTABLE;
        assert_eq!(decode(encoded, QuotedPrintable), (expected.to_owned(), noted), "{encoded}");
    }
}

#[test]
fn a_very_long_run_of_blanks_is_kept_before_text() {
    let encoded = format!("a{}b", " ".repeat(1_000_000));
    assert_eq!(decode(&encoded, QuotedPrintable).0, encoded);
}

#[test]
fn identity_encodings_copy_and_an_unknown_one_is_noted() {
    for encoding in [SevenBit, EightBit, Binary] {
        assert_eq!(decode("a=3D\r\n\0b", encoding), ("a=3D\r\n\0b".to_owned(), MimeAnomalies::NONE));
    }

    assert_eq!(decode("data", Unknown), ("data".to_owned(), MimeAnomalies::UNKNOWN_TRANSFER_ENCODING));
}

#[test]
fn the_size_limit_cuts_the_output() {
    let zeros = STANDARD.encode(vec![0; 10_000]);
    let letters = "a".repeat(10_000);
    for (encoding, body) in [(Base64, &zeros), (QuotedPrintable, &letters), (SevenBit, &letters)] {
        let (decoded, result) = decode_up_to(body.as_bytes(), encoding, 100);
        assert_eq!(decoded.len(), 100);
        assert!(result.truncated);
        assert!(result.anomalies.has_any(MimeAnomalies::DECODED_SIZE_LIMIT));
    }

    let (_, exact) = decode_up_to(&[b'a'; 100], SevenBit, 100);
    assert_eq!(exact, DecodeResult { bytes_written: 100, truncated: false, anomalies: MimeAnomalies::NONE });
}

#[test]
fn the_decoded_length_is_counted_up_to_the_limit() {
    let zeros = STANDARD.encode(vec![0; 100_000]);
    assert_eq!(decoded_length(zeros.as_bytes(), Base64, usize::MAX), 100_000);
    assert_eq!(decoded_length(zeros.as_bytes(), Base64, 10), 10);
    assert_eq!(decoded_length(b"abcdef", SevenBit, 4), 4);
}

#[test]
fn base64_is_written_in_lines_of_76_characters_without_a_final_line_break() {
    let data = Random::new(3).bytes(1000);
    let mut encoded = Vec::new();
    append_base64(&mut encoded, &data);
    let text = text_of(&encoded);
    let lines: Vec<&str> = text.split("\r\n").collect();
    assert_eq!(lines[0].len(), 76);
    assert!(lines.iter().all(|line| (1..=76).contains(&line.len())));
    assert_eq!(STANDARD.decode(lines.concat()), Ok(data));
    let mut empty = Vec::new();
    append_base64(&mut empty, b"");
    assert!(empty.is_empty());
}

#[test]
fn quoted_printable_text_decodes_to_itself_with_crlf_line_ends() {
    let long = format!("{}{}{}", "é".repeat(500), "a".repeat(500), "=".repeat(200));
    let texts = [
        "plain ascii\r\nsecond line",
        "café über",
        "trailing space \r\nand tab\t\r\n",
        "equals = sign",
        "bare\nlf lines\nhere",
        "\r\n\r\n",
        "",
        ".dot line\r\n.second",
        &long,
    ];
    for text in texts {
        let encoded = quoted_printable(text.as_bytes());
        for line in encoded.split("\r\n") {
            assert!(line.len() <= 76 && !line.ends_with([' ', '\t']), "{line:?}");
        }

        let expected = text.replace("\r\n", "\n").replace('\n', "\r\n");
        assert_eq!(decode(&encoded, QuotedPrintable), (expected, MimeAnomalies::NONE));
    }
}

#[test]
fn a_line_after_a_soft_break_never_starts_with_two_dashes() {
    for filler in [60, 68, 69, 70, 74] {
        let text = format!("é{}--bnd--\r\nnext", "x".repeat(filler));
        for line in quoted_printable(text.as_bytes()).split("\r\n") {
            assert!(!line.starts_with("--") && line.len() <= 76, "{line}");
        }
    }
}

#[test]
fn the_encoding_of_a_text_depends_on_its_bytes_and_line_lengths() {
    let long = "a".repeat(2000);
    let long_with_accent = format!("{long}é");
    let cases = [
        ("hello\r\nworld", false, SevenBit),
        ("hello café world", false, QuotedPrintable),
        ("hello café world", true, EightBit),
        ("世界世界", false, Base64),
        (&long, false, QuotedPrintable),
        (&long_with_accent, true, QuotedPrintable),
        ("a\0b", false, Base64),
    ];
    for (text, allow_eight_bit, expected) in cases {
        let chosen = choose_for_text(text.as_bytes(), allow_eight_bit, 998);
        assert_eq!(chosen, expected, "{} bytes", text.len());
    }
}
