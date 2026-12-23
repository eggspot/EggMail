use eggmail_mime::encoded_words::{LongWords, decode, encode};
use eggmail_mime::folding::fold;
use eggmail_mime::inspection::{contains_bare_cr, contains_bare_lf, inspect};
use eggmail_mime::transfer_encoding::{append_quoted_printable, decode_to};
use eggmail_mime::{
    AddressList, Attachment, ContentTransferEncoding, ContentType, ExtractedContent, Mailbox, MimeLimits, date,
};
use eggmail_testkit::Random;
use time::{OffsetDateTime, UtcOffset};

use crate::support::{build, builder, parse, text_of};

const CASES: usize = 500;

fn is_header_text(c: char) -> bool {
    !c.is_control() && !matches!(c, '\u{2028}' | '\u{2029}')
}

#[test]
fn quoted_printable_round_trips_any_bytes_with_crlf_line_ends() {
    let mut random = Random::new(1);
    for _ in 0..CASES {
        let length = random.below(300);
        let data = random.bytes(length);
        let mut encoded = Vec::new();
        append_quoted_printable(&mut encoded, &data);
        for line in text_of(&encoded).split("\r\n") {
            assert!(line.len() <= 76 && !line.ends_with([' ', '\t']), "{line:?}");
        }

        let mut decoded = Vec::new();
        decode_to(&encoded, ContentTransferEncoding::QuotedPrintable, usize::MAX, &mut decoded);
        let mut expected = Vec::new();
        for (index, byte) in data.iter().enumerate() {
            if *byte == b'\n' && (index == 0 || data[index - 1] != b'\r') {
                expected.push(b'\r');
            }

            expected.push(*byte);
        }

        assert_eq!(decoded, expected);
    }
}

#[test]
fn encoded_words_round_trip_any_text() {
    let mut random = Random::new(2);
    for _ in 0..CASES {
        let text = random.any_text(120);
        let encoded = encode(&text, LongWords::Encode);
        assert!(encoded.is_ascii(), "{text:?}");
        assert!(encoded.split([' ', '\t']).filter(|word| word.starts_with("=?utf-8?")).all(|word| word.len() <= 75));
        assert_eq!(decode(&encoded), text);
    }
}

#[test]
fn parsers_accept_any_text_and_keep_their_limits() {
    let mut random = Random::new(3);
    let limits = MimeLimits { max_addresses: 20, max_parameters: 5, ..MimeLimits::default() };
    for _ in 0..CASES * 4 {
        let text = random.any_text(200);
        assert!(decode(&text).chars().count() <= text.len() * 3);
        assert!(AddressList::parse_with(&text, &limits).mailbox_count() <= 20);
        let content_type = ContentType::parse_with(&text, &limits);
        assert!(!content_type.media_type().is_empty() && content_type.parameters().len() <= 5);
        date::parse(&text);
    }
}

#[test]
fn display_names_round_trip() {
    let mut random = Random::new(4);
    for _ in 0..CASES {
        let name: String = random.any_text(60).chars().filter(|c| is_header_text(*c)).collect();
        let name = name.trim();
        if name.is_empty() {
            continue;
        }

        let mailbox = Mailbox::create(Some(name), "user@example.com").expect("a valid mailbox");
        for allow_utf8 in [false, true] {
            let written = mailbox.to_header_value(allow_utf8).expect("a printable name");
            assert_eq!(Mailbox::parse(&written).as_ref(), Some(&mailbox), "{written}");
        }
    }
}

#[test]
fn dates_round_trip_with_their_offset() {
    let mut random = Random::new(5);
    for _ in 0..CASES {
        let seconds = i64::try_from(random.below(200_000_000_000)).expect("a small number") - 2_000_000_000;
        let quarters = i32::try_from(random.below(113)).expect("a small number") - 56;
        let offset = UtcOffset::from_whole_seconds(quarters * 15 * 60).expect("an offset of at most 14 hours");
        let value = OffsetDateTime::from_unix_timestamp(seconds).expect("a valid time").to_offset(offset);
        let parsed = date::parse(&date::format(value));
        assert_eq!(parsed.map(|date| (date, date.offset())), Some((value, offset)));
    }
}

#[test]
fn folding_keeps_the_text_and_the_line_length() {
    let mut random = Random::new(6);
    for _ in 0..CASES {
        let words: Vec<String> = (0..random.in_range(1..60))
            .map(|_| {
                let length = random.in_range(1..120);
                random.text("abcXYZ019!#$%&'*+-/=?^_`{|}~", length)
            })
            .collect();
        let value = words.join(" ");
        let folded = fold("X-Test", &value, false).expect("words that fit a line");
        for (index, line) in folded.lines().enumerate() {
            let is_one_word = line.split_whitespace().count() <= if index == 0 { 2 } else { 1 };
            assert!(line.len() <= 78 || is_one_word, "{line}");
            assert!(index == 0 || line.starts_with(' '), "{line}");
        }

        assert_eq!(folded.replace("\r\n", ""), format!("X-Test: {value}"));
    }
}

#[test]
fn a_built_message_reads_back_as_its_model() {
    let mut random = Random::new(7);
    for _ in 0..200 {
        let subject: String = random.any_text(80).chars().filter(|c| is_header_text(*c)).collect();
        let subject = subject.trim().to_owned();
        let text = random.any_text(300).replace('\0', "");
        let length = random.below(500);
        let payload = random.bytes(length);
        let mut builder = builder();
        builder.subject = Some(subject.clone());
        builder.text_body = Some(text.clone());
        let file = Attachment::new("file.bin", "application/octet-stream", payload.clone());
        builder.attachments.push(file.expect("a valid attachment"));
        let raw = build(&builder);
        assert!(raw.is_ascii() && !contains_bare_lf(&raw) && !contains_bare_cr(&raw));
        assert!(inspect(&raw).longest_body_line <= 998);

        let message = parse(&raw);
        let content = ExtractedContent::extract(&message, usize::MAX);
        assert_eq!(content.subject.as_deref(), Some(subject.as_str()));
        let expected = text.replace("\r\n", "\n").replace('\r', "\n").replace('\n', "\r\n");
        let line_ends = ['\r', '\n'];
        let actual = content.text_body.as_deref().unwrap_or_default();
        assert_eq!(actual.trim_end_matches(line_ends), expected.trim_end_matches(line_ends));
        assert_eq!(*message.root().children()[1].decoded_body(), *payload);
        assert_eq!(content.attachments.len(), 1);
        assert_eq!(content.attachments[0].size, payload.len());
    }
}
