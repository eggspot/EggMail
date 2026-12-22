use super::has_unsafe_character;

#[test]
fn control_characters_line_separators_and_direction_overrides_are_unsafe() {
    for unsafe_character in [
        '\0', '\u{1}', '\u{1f}', '\t', '\n', '\r', '\u{7f}', '\u{80}', '\u{85}', '\u{9f}', '\u{2028}', '\u{2029}',
        '\u{202a}', '\u{202b}', '\u{202c}', '\u{202d}', '\u{202e}', '\u{2066}', '\u{2067}', '\u{2068}', '\u{2069}',
    ] {
        for text in [format!("{unsafe_character}"), format!("a{unsafe_character}b"), format!("a{unsafe_character}")] {
            assert!(has_unsafe_character(&text), "{text:?}");
        }
    }
}

#[test]
fn text_in_any_script_is_safe() {
    for text in [
        "",
        "plain name",
        "Müller & Söhne",
        "Zoë",
        "名前",
        "株式会社 Example",
        "한국어",
        "ไทย",
        "हिन्दी",
        "עברית",
        "דוח רבעוני",
        "العربية",
        "تقرير",
        "فارسی",
        "می\u{200c}خواهم",
        "ශ්\u{200d}රී",
        "a\u{200e}b",
        "a\u{200f}b",
        "a\u{61c}b",
        "😀 emoji",
        "👨\u{200d}👩\u{200d}👧",
        "\u{2764}\u{fe0f}",
        "e\u{301}",
        "a\u{a0}b",
        "a\u{2003}b",
    ] {
        assert!(!has_unsafe_character(text), "{text:?}");
    }
}

#[test]
fn the_neighbours_of_the_direction_overrides_are_safe() {
    for character in '\u{2000}'..='\u{206f}' {
        let is_override = matches!(
            character,
            '\u{2028}' | '\u{2029}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'
        );
        assert_eq!(has_unsafe_character(&format!("a{character}b")), is_override, "{}", character.escape_unicode());
    }
}
