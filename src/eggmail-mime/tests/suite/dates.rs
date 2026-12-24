use eggmail_mime::date::{format, parse};
use time::macros::datetime;

#[test]
fn dates_of_current_and_obsolete_syntax_are_parsed() {
    let cases = [
        ("Mon, 05 Oct 2026 14:03:09 +0200", datetime!(2026-10-05 14:03:09 +2)),
        ("5 Oct 2026 14:03 +0000", datetime!(2026-10-05 14:03 UTC)),
        ("Mon, 5 Oct 2026 14:03:09 -0530", datetime!(2026-10-05 14:03:09 -5:30)),
        ("Mon, 05 Oct 2026 14:03:09 GMT", datetime!(2026-10-05 14:03:09 UTC)),
        ("Mon, 05 Oct 2026 14:03:09 UT", datetime!(2026-10-05 14:03:09 UTC)),
        ("Mon, 05 Oct 2026 14:03:09 EST", datetime!(2026-10-05 14:03:09 -5)),
        ("Mon, 05 Oct 2026 14:03:09 EDT", datetime!(2026-10-05 14:03:09 -4)),
        ("Mon, 05 Oct 2026 14:03:09 CST", datetime!(2026-10-05 14:03:09 -6)),
        ("Mon, 05 Oct 2026 14:03:09 PDT", datetime!(2026-10-05 14:03:09 -7)),
        ("Mon, 05 Oct 2026 14:03:09 MST", datetime!(2026-10-05 14:03:09 -7)),
        ("Mon, 05 Oct 2026 14:03:09 Z", datetime!(2026-10-05 14:03:09 UTC)),
        ("Mon, 05 Oct 2026 14:03:09 J", datetime!(2026-10-05 14:03:09 UTC)),
        ("Mon, 05 Oct 26 14:03:09 +0000", datetime!(2026-10-05 14:03:09 UTC)),
        ("Mon, 05 Oct 99 14:03:09 +0000", datetime!(1999-10-05 14:03:09 UTC)),
        ("Mon, 05 Oct 126 14:03:09 +0000", datetime!(2026-10-05 14:03:09 UTC)),
        ("Mon, 05 Oct 2026 14:03:09", datetime!(2026-10-05 14:03:09 UTC)),
        ("Mon, 05 Oct 2026 14:03:09 +0200 (CEST)", datetime!(2026-10-05 14:03:09 +2)),
        ("(c) Mon, (c) 05 Oct 2026 14:03:09 +0200", datetime!(2026-10-05 14:03:09 +2)),
        ("mon, 05 OCT 2026 14:03:09 +0200", datetime!(2026-10-05 14:03:09 +2)),
        ("Tue, 29 Feb 2028 23:59:60 +0000", datetime!(2028-02-29 23:59:59 UTC)),
        ("05 Oct 2026 14:03:09 +02", datetime!(2026-10-05 14:03:09 +2)),
    ];
    for (text, expected) in cases {
        let parsed = parse(text).expect(text);
        assert_eq!((parsed, parsed.offset()), (expected, expected.offset()), "{text}");
    }
}

#[test]
fn text_that_is_no_date_is_refused() {
    let cases = [
        "",
        "not a date",
        "Mon, 32 Oct 2026 14:03:09 +0000",
        "Mon, 05 Foo 2026 14:03:09 +0000",
        "Mon, 05 Oct 2026 25:03:09 +0000",
        "Mon, 05 Oct 2026 14:61:09 +0000",
        "Mon, 31 Feb 2026 14:03:09 +0000",
        "Mon, 05 Oct 2026 14:03:09 +9900",
        "Mon, 05 Oct 2026 14:03:09 +1",
        "Mon, 05 Oct 2026",
        "14:03:09",
    ];
    for text in cases {
        assert_eq!(parse(text), None, "{text}");
    }
}

#[test]
fn dates_are_written_as_rfc_5322_asks() {
    let cases = [
        (datetime!(2026-10-05 14:03:09 +2), "Mon, 05 Oct 2026 14:03:09 +0200"),
        (datetime!(2023-01-01 00:00 UTC), "Sun, 01 Jan 2023 00:00:00 +0000"),
        (datetime!(2025-12-31 23:59:59 -9:30), "Wed, 31 Dec 2025 23:59:59 -0930"),
        (datetime!(2026-03-04 05:06:07 +5:30), "Wed, 04 Mar 2026 05:06:07 +0530"),
        (datetime!(1970-01-01 00:00 UTC), "Thu, 01 Jan 1970 00:00:00 +0000"),
    ];
    for (value, expected) in cases {
        assert_eq!(format(value), expected);
        assert_eq!(parse(expected).map(|date| (date, date.offset())), Some((value, value.offset())));
    }
}

#[test]
fn a_very_long_value_is_refused_quickly() {
    assert_eq!(parse(&"(".repeat(100_000)), None);
    assert_eq!(parse(&"9".repeat(100_000)), None);
}
