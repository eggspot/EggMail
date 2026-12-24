use time::macros::datetime;

use super::{Place, SearchText};

#[test]
fn operators_narrow_the_search_and_the_rest_are_words() {
    let folder = |name: &str| Some(Place::Folder(name.to_owned()));
    let words = |words: &str| SearchText { words: words.to_owned(), ..SearchText::default() };
    let cases = [
        ("", SearchText::default()),
        ("  hóa đơn   tháng 10 ", words("hóa đơn tháng 10")),
        ("from:lan@example.vn invoice", SearchText { from: Some("lan@example.vn".to_owned()), ..words("invoice") }),
        ("FROM:Lan", SearchText { from: Some("Lan".to_owned()), ..words("") }),
        ("from:\"Lan Anh\" x", SearchText { from: Some("Lan Anh".to_owned()), ..words("x") }),
        ("has:attachment", SearchText { has_attachment: Some(true), ..words("") }),
        ("is:unread is:starred", SearchText { is_seen: Some(false), is_flagged: Some(true), ..words("") }),
        ("is:read", SearchText { is_seen: Some(true), ..words("") }),
        ("in:sent", SearchText { place: folder("sent"), ..words("") }),
        ("in:\"Khách hàng/2026\" a", SearchText { place: folder("Khách hàng/2026"), ..words("a") }),
        ("in:Anywhere", SearchText { place: Some(Place::Everywhere), ..words("") }),
        (
            "after:2026-10-01 before:2026-11-01",
            SearchText {
                after: Some(datetime!(2026-10-01 0:00 UTC)),
                before: Some(datetime!(2026-11-01 0:00 UTC)),
                ..words("")
            },
        ),
    ];
    for (text, expected) in cases {
        assert_eq!(SearchText::parse(text), expected, "{text:?}");
    }
}

#[test]
fn what_is_no_operator_is_searched_as_words() {
    let cases = [
        ("from:", "from:"),
        ("is:important", "is:important"),
        ("has:cats", "has:cats"),
        ("before:yesterday", "before:yesterday"),
        ("https://example.com/a", "https://example.com/a"),
        ("\"from:lan\"", "from:lan"),
        ("\"is:unread mail\" now", "is:unread mail now"),
        ("\"never closed", "never closed"),
        ("\" \" \"\"", ""),
        (":x", ":x"),
    ];
    for (text, words) in cases {
        assert_eq!(
            SearchText::parse(text),
            SearchText { words: words.to_owned(), ..SearchText::default() },
            "{text:?}"
        );
    }
}
