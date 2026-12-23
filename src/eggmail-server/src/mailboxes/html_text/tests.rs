use std::time::{Duration, Instant};

use super::{shown_text_of, text_of};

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

#[test]
fn only_what_a_reader_sees_is_shown() {
    let hidden = [
        "<div style=\"display:none\">",
        "<div style='DISPLAY : None !important'>",
        "<div style=display:none>",
        "<div style=\"display&#58;none\">",
        "<div hidden>",
        "<div style=\"visibility:hidden\">",
        "<div style=\"opacity:0\">",
        "<div style=\"font-size:0\">",
        "<div style=\"color:#111;font-size:1px\">",
        "<div style=\"font-size:0.01em\">",
        "<div style=\"max-height:0;overflow:hidden\">",
        "<div style=\"position:absolute;left:-9999px\">",
        "<div style=\"text-indent:-5000px\">",
        "<div style=\"color:#fff;background-color:#fff\">",
        "<div style=\"color:transparent\">",
    ];
    for tag in hidden {
        let html = format!("<p>before</p>{tag}secret<div>deeper</div> secret</div><p>after</p>");
        assert_eq!(shown_text_of(&html), "before\nafter", "{tag}");
        assert_eq!(text_of(&html), "before\nsecret\ndeeper\nsecret\nafter", "{tag}");
    }
}

#[test]
fn what_is_visible_stays() {
    let cases = [
        ("<div style=\"display:block;font-size:12px;opacity:0.8\">x</div>", "x"),
        ("<div style=\"max-height:0\">x</div>", "x"),
        ("<div style=\"color:#fff;background-color:#000\">x</div>", "x"),
        ("<div class=hidden data-hidden=1>x</div>", "x"),
        ("<img style=\"display:none\" src=x>after", "after"),
        ("<ul><li style=\"display:none\">gone<li>here</ul>", "here"),
        ("<p hidden>gone<p>here", "here"),
        ("<ul><li hidden>gone<div>gone</div>gone</ul>here", "here"),
        ("<div hidden>never closed", ""),
        ("<div style=\"left:-100px\">x</div>", "x"),
    ];
    for (html, expected) in cases {
        assert_eq!(shown_text_of(html), expected, "{html}");
    }
}

#[test]
fn links_show_where_they_lead() {
    let cases = [
        ("<a href=\"https://a.example/x?y=1&amp;z=2\">Confirm</a> now", "Confirm (https://a.example/x?y=1&z=2) now"),
        ("<a href=\"https://a.example/\">https://a.example/</a>", "https://a.example/"),
        ("<a href='https://evil.example/'>https://bank.example/</a>", "https://bank.example/ (https://evil.example/)"),
        ("<a href=mailto:an@example.com>Write</a>", "Write (mailto:an@example.com)"),
        ("<a href=\"javascript:alert(1)\">x</a><a name=y>z</a>", "xz"),
        (
            "<a href=https://a.example/1>one<a href=https://a.example/2>two",
            "one (https://a.example/1)two (https://a.example/2)",
        ),
        ("<a href=\"https://a.example/ b\">x</a>", "x"),
    ];
    for (html, expected) in cases {
        assert_eq!(shown_text_of(html), expected, "{html}");
    }
}

#[test]
fn hostile_markup_that_hides_text_is_read_in_linear_time() {
    let parts =
        ["<div hidden>", "<p hidden>", "<a href=https://a.example/>", "<a ", "<b style=\"", "<i a=b ", "<a href='&"];
    for part in parts {
        let html = part.repeat(400_000 / part.len());
        let started = Instant::now();
        shown_text_of(&html);
        assert!(started.elapsed() < Duration::from_secs(10), "{part}");
    }
}
