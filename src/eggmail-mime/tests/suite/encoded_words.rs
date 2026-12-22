use std::borrow::Cow;

use eggmail_mime::encoded_words::{LongWords, decode, decode_noting, decode_word, encode};
use eggmail_mime::{MimeAnomalies, charsets};
use eggmail_testkit::finishes_within_a_minute;

#[test]
fn encoded_words_are_decoded() {
    let cases = [
        ("=?utf-8?B?SGVsbG8=?=", "Hello"),
        ("=?UTF-8?Q?Hello_World?=", "Hello World"),
        ("=?iso-8859-1?Q?caf=E9?=", "café"),
        ("=?windows-1252?Q?=80uro?=", "€uro"),
        ("=?utf-8?q?lower?=", "lower"),
        ("=?utf-8*en?Q?language?=", "language"),
        ("=?shift_jis?B?k/qWe4zq?=", "日本語"),
        ("=?gb2312?B?1tDOxA==?=", "中文"),
        ("plain text", "plain text"),
        ("a =?utf-8?Q?b?= c", "a b c"),
    ];
    for (text, expected) in cases {
        assert_eq!(decode(text), expected, "{text}");
    }
}

#[test]
fn blanks_between_adjacent_encoded_words_are_dropped() {
    let cases = [
        ("=?utf-8?Q?a?= =?utf-8?Q?b?=", "ab"),
        ("=?utf-8?Q?a?=\r\n =?utf-8?Q?b?=", "ab"),
        ("=?utf-8?Q?a?= b", "a b"),
        ("a =?utf-8?Q?b?=", "a b"),
        ("a  =?utf-8?Q?b?=", "a  b"),
        ("=?iso-8859-1?Q?=E9?= =?utf-8?Q?=E2=82=AC?=", "é€"),
    ];
    for (text, expected) in cases {
        assert_eq!(decode(text), expected, "{text}");
    }
}

#[test]
fn a_character_split_across_adjacent_words_is_put_together() {
    assert_eq!(decode("=?utf-8?B?4g==?= =?utf-8?B?gqw=?="), "€");
    assert_eq!(decode("=?utf-8?Q?=E2?= =?utf-8?Q?=82=AC?="), "€");
}

#[test]
fn malformed_encoded_words_are_kept_as_text() {
    let long_charset = format!("=?{}?Q?x?=", "a".repeat(5000));
    let cases = [
        "=?utf-8?B?!!!?=",
        "=?utf-8?X?abc?=",
        "=?utf-8?B?abc",
        "=??B?abc?=",
        "=?utf-8?Q?a b?=",
        "=?",
        "=?=?=?=?",
        "=?é?Q?x?=",
        &long_charset,
    ];
    for text in cases {
        assert_eq!(decode(text), text);
    }
}

#[test]
fn an_unknown_charset_is_read_as_utf8_or_else_as_windows_1252() {
    let mut anomalies = MimeAnomalies::NONE;
    assert_eq!(decode_noting("=?x-no-such-charset?Q?caf=C3=A9?=", &mut anomalies), "café");
    assert!(anomalies.has_any(MimeAnomalies::UNKNOWN_CHARSET));
    assert_eq!(decode("=?x-no-such-charset?Q?caf=E9?="), "café");
}

#[test]
fn utf7_is_never_interpreted() {
    for charset in ["utf-7", "UTF-7", "unicode-1-1-utf-7"] {
        assert_eq!(decode(&format!("=?{charset}?Q?+2D3cAA-?=")), "+2D3cAA-");
        assert_eq!(charsets::find(charset), None);
    }
}

#[test]
fn charsets_common_in_mail_are_known_and_odd_names_are_refused() {
    let known = [
        "windows-1252",
        "iso-8859-2",
        "koi8-r",
        "big5",
        "euc-kr",
        "gbk",
        "gb18030",
        "iso-2022-jp",
        "windows-1251",
        "cp932",
    ];
    for name in known {
        assert!(charsets::find(name).is_some(), "{name}");
    }

    assert_eq!(charsets::find("utf-8; rm -rf"), None);
    assert_eq!(charsets::find(""), None);
    assert!(charsets::find("UTF-8").is_some_and(charsets::Charset::is_utf8));
}

#[test]
fn many_encoded_words_and_pathological_text_are_read_in_linear_time() {
    let (many, flood) = finishes_within_a_minute(|| {
        for text in ["=?a?B?".repeat(100_000), "=?x?".repeat(200_000), format!("=?utf-8?B?{}", "A".repeat(1_000_000))]
        {
            decode(&text);
        }

        let distinct_charsets: String = (0..5000).map(|i| format!("=?x{i}?Q?a?=")).collect();
        (decode(&"=?utf-8?Q?a?= ".repeat(50_000)).len(), decode(&distinct_charsets).len())
    });
    assert_eq!((many, flood), (50_001, 5000));
}

#[test]
fn text_with_nothing_to_decode_is_borrowed() {
    assert!(matches!(decode("nothing here"), Cow::Borrowed(_)));
}

#[test]
fn a_single_word_is_decoded_only_when_it_is_the_whole_text() {
    assert_eq!(decode_word("=?utf-8?Q?a?=").as_deref(), Some("a"));
    assert_eq!(decode_word("=?utf-8?Q?a?= tail"), None);
    assert_eq!(decode_word("plain"), None);
}

#[test]
fn ascii_text_is_not_encoded() {
    let text = "Plain ASCII subject, with punctuation!";
    assert!(matches!(encode(text, LongWords::Encode), Cow::Borrowed(same) if same == text));
}

#[test]
fn encoded_text_decodes_to_itself() {
    let texts = [
        "Café",
        "Hello 世界",
        "€100 discount – today only",
        "Re: Über café à la carte, s'il vous plaît",
        "emoji \u{1F600} here",
        "leading ascii words then é and trailing words",
        "=?looks like an encoded word?=",
    ];
    for text in texts {
        let encoded = encode(text, LongWords::Encode);
        assert!(encoded.is_ascii(), "{encoded}");
        assert_eq!(decode(&encoded), text);
    }
}

#[test]
fn an_encoded_word_has_at_most_75_characters_and_whole_characters() {
    let text = "世界\u{1F600}é".repeat(60);
    let encoded = encode(&text, LongWords::Encode);
    for word in encoded.split(' ') {
        assert!(word.starts_with("=?utf-8?") && word.len() <= 75, "{word}");
        assert!(decode_word(word).is_some_and(|part| !part.contains(char::REPLACEMENT_CHARACTER)), "{word}");
    }

    assert_eq!(decode(&encoded), text);
}

#[test]
fn the_shorter_of_the_two_encodings_is_used() {
    let mostly_ascii = "résumé written in plain english with a lot more plain ascii text in the middle résumé";
    assert!(encode(mostly_ascii, LongWords::Encode).contains("?Q?"));
    assert!(encode("世界世界世界", LongWords::Encode).contains("?B?"));
}

#[test]
fn only_the_words_that_need_it_are_encoded() {
    let encoded = encode("Dear Café owner, hello", LongWords::Encode);
    assert!(encoded.starts_with("Dear =?") && encoded.ends_with("?= owner, hello"), "{encoded}");
}

#[test]
fn a_very_long_ascii_word_is_encoded_so_that_it_folds_unless_it_must_be_kept() {
    let word = "x".repeat(2000);
    let encoded = encode(&word, LongWords::Encode);
    assert!(encoded.starts_with("=?"));
    assert_eq!(decode(&encoded), word);
    assert_eq!(encode(&word, LongWords::Keep), word);
}
