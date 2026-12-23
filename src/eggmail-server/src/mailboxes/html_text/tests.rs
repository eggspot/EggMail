use std::time::{Duration, Instant};

use super::text_of;

#[test]
fn html_becomes_the_text_a_reader_sees() {
    let cases = [
        ("<p>Hello</p><p>World</p>", "Hello\nWorld"),
        ("Hello   \r\n  <b>big</b>\tworld", "Hello big world"),
        ("one<br>two<br/>three", "one\ntwo\nthree"),
        ("<table><tr><td>Total</td><td>12</td></tr><tr><td>Tax</td></tr></table>", "Total 12\nTax"),
        ("<ul><li>a<li>b</ul>after", "a\nb\nafter"),
        ("<head><title>Shown in a tab</title><style>p { color: red }</style></head><body>Hi</body>", "Hi"),
        ("<SCRIPT>if (a < b) { alert('</p>') }</SCRIPT>text", "text"),
        ("a<!-- hidden > still hidden -->b", "ab"),
        ("<a title=\"5 > 3\" href='x'>link</a>", "link"),
        ("1 < 2 and 3 <4", "1 < 2 and 3 <4"),
        ("<!DOCTYPE html><html><body>x</body></html>", "x"),
        ("", ""),
        ("<div><div></div></div>", ""),
    ];
    for (html, expected) in cases {
        assert_eq!(text_of(html), expected, "{html}");
    }
}

#[test]
fn entities_are_decoded_once() {
    let cases = [
        ("a &amp; b", "a & b"),
        ("&amp;lt;", "&lt;"),
        ("&#273;&#x1EBF;n", "đến"),
        ("&eacute;&Yacute;&yuml;&divide;", "éÝÿ÷"),
        ("one&nbsp;two", "one two"),
        ("AT&T &unknown; &#0; &#xD800;", "AT&T &unknown; &#0; &#xD800;"),
        ("&hellip;&mdash;&euro;", "…—€"),
        ("R&D;", "R&D;"),
    ];
    for (html, expected) in cases {
        assert_eq!(text_of(html), expected, "{html}");
    }
}

#[test]
fn html_that_ends_too_early_loses_no_readable_text() {
    let cases = [
        ("text <b", "text"),
        ("text <a href=\"x>link</a> more", "text link more"),
        ("text <!-- never closed", "text"),
        ("text <script>never closed", "text"),
        ("text <", "text <"),
        ("&", "&"),
    ];
    for (html, expected) in cases {
        assert_eq!(text_of(html), expected, "{html}");
    }
}

#[test]
fn hostile_markup_is_read_in_linear_time() {
    for part in ["<a title=\"", "<!--", "<script>", "</", "<", "&", "&#x"] {
        let html = part.repeat(400_000 / part.len());
        let started = Instant::now();
        text_of(&html);
        assert!(started.elapsed() < Duration::from_secs(10), "{part}");
    }
}
