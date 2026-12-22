use super::{do_overlap, normalize_pattern};

#[test]
fn patterns_overlap_the_way_the_delivery_matches_them() {
    let cases = [
        ("a.example", "a.example", true),
        ("a.example", "b.example", false),
        ("*.a.example", "x.a.example", true),
        ("*.a.example", "a.example", false),
        ("*.a.example", "*.b.a.example", true),
        ("*.a.example", "*.a.example", true),
        ("*.a.example", "*.c.example", false),
        ("*", "anything.example", true),
        ("*", "*", true),
        ("deep.x.a.example", "*.a.example", true),
        ("xa.example", "*.a.example", false),
    ];
    for (one, other, is_expected) in cases {
        assert_eq!(do_overlap(one, other), is_expected, "{one} and {other}");
        assert_eq!(do_overlap(other, one), is_expected, "{other} and {one}");
    }
}

#[test]
fn a_pattern_is_a_domain_a_wildcard_below_one_or_everything() {
    let cases = [
        (" * ", Some("*")),
        ("Example.COM.", Some("example.com")),
        ("*.Corp.Example", Some("*.corp.example")),
        ("*.", None),
        ("*.*", None),
        ("a*.example", None),
        ("-a.example", None),
        ("192.0.2.1", None),
        ("*.192.0.2.1", None),
        ("a b.example", None),
        ("", None),
    ];
    for (text, expected) in cases {
        assert_eq!(normalize_pattern(text).as_deref(), expected, "{text:?}");
    }
}
