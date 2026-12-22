use eggmail_dkim::tag_list::{InvalidTagList, TagList};
use eggmail_dkim::tag_values::{base64, decimal, encode_quoted_printable, quoted_printable};

fn parse(text: &str) -> Result<TagList<'_>, InvalidTagList> {
    TagList::parse(text.as_bytes(), 0, 8)
}

#[test]
fn well_formed_lists_are_accepted() {
    let cases = [
        ("a=1;b=2", 2),
        (" a = 1 ; b = 2 ; ", 2),
        ("a=1;;b=2", 2),
        ("a=\r\n b\r\n c;", 1),
        ("", 0),
        (" \r\n ", 0),
        ("a=;", 1),
        ("a_1=x", 1),
    ];

    for (text, count) in cases {
        assert_eq!(parse(text).map(|list| list.tags().len()), Ok(count), "{text:?}");
    }
}

#[test]
fn malformed_lists_are_rejected_with_the_reason() {
    let cases = [
        ("a", InvalidTagList::MissingEquals),
        ("=1", InvalidTagList::InvalidName),
        ("1a=1", InvalidTagList::InvalidName),
        ("a b=1", InvalidTagList::MissingEquals),
        ("a=\u{1}", InvalidTagList::InvalidCharacter),
        ("a=é", InvalidTagList::InvalidCharacter),
        ("a=1; ;b", InvalidTagList::MissingEquals),
        ("a=1; b=2; a=3", InvalidTagList::DuplicateTag),
    ];

    for (text, error) in cases {
        assert_eq!(parse(text).map(|_| ()), Err(error), "{text:?}");
    }
}

#[test]
fn the_number_of_tags_is_limited() {
    let list = |text: &'static str| TagList::parse(text.as_bytes(), 0, 3).map(|list| list.tags().len());

    assert_eq!(list("a=1; b=2; c=3;"), Ok(3));
    assert_eq!(list("a=1; b=2; c=3; d=4"), Err(InvalidTagList::TooManyTags));
}

#[test]
fn trimming_a_value_keeps_the_folding_inside_it() {
    let text = "a= \r\n x \r\n y \r\n ;";
    let list = parse(text).expect("a tag list");

    assert_eq!(list.value("a"), Some(b"x \r\n y".as_slice()));
    assert_eq!(list.tags()[0].untrimmed_value, 2..text.len() - 1);
}

#[test]
fn names_are_matched_exactly_and_the_start_offset_is_skipped() {
    let list = TagList::parse(b"Name: a=1; ab=2", 5, 8).expect("a tag list");

    assert_eq!(list.value("a"), Some(b"1".as_slice()));
    assert_eq!(list.value("ab"), Some(b"2".as_slice()));
    assert_eq!(list.value("A"), None);
}

#[test]
fn quoted_printable_decodes_only_equals_escapes() {
    let cases = [("a%3Db", "a%3Db"), ("a=3Db", "a=b"), ("a=3D=3b", "a=;"), ("a b\r\n c", "abc")];

    for (text, expected) in cases {
        assert_eq!(quoted_printable(text.as_bytes()).as_deref(), Some(expected), "{text:?}");
    }

    for text in ["a=", "a=4", "a=ZZ", "=C3"] {
        assert_eq!(quoted_printable(text.as_bytes()), None, "{text:?}");
    }
}

#[test]
fn quoted_printable_text_survives_a_round_trip() {
    for text in ["plain@example.com", "a;b=c|d e", "ü@example.com"] {
        let encoded = encode_quoted_printable(text);
        assert!(encoded.bytes().all(|b| b.is_ascii_graphic() && b != b';'), "{encoded}");
        assert_eq!(quoted_printable(encoded.as_bytes()).as_deref(), Some(text));
    }
}

#[test]
fn base64_is_limited_and_must_be_padded() {
    assert_eq!(base64(b"QUJD", 3).as_deref(), Some(b"ABC".as_slice()));
    assert_eq!(base64(b"QU\r\n\tJD", 10).as_deref(), Some(b"ABC".as_slice()));
    assert_eq!(base64(b"", 10).as_deref(), Some(b"".as_slice()));
    assert_eq!(base64(b"QUJDREVG", 3), None);
    assert_eq!(base64(b"QUJDRA==", 3), None);
    assert_eq!(base64(b"QUJ", 10), None);
    assert_eq!(base64(b"QU!D", 10), None);
    assert_eq!(base64(&[b'A'; 5000], 100), None);
    assert_eq!(base64(&[b'A'; 5000], 4000).map(|decoded| decoded.len()), Some(3750));
}

#[test]
fn decimals_have_one_to_fifteen_digits() {
    assert_eq!(decimal(b"0"), Some(0));
    assert_eq!(decimal(b"999999999999999"), Some(999_999_999_999_999));

    for text in ["", "1000000000000000", "-1", "1a", " 1"] {
        assert_eq!(decimal(text.as_bytes()), None, "{text:?}");
    }
}
