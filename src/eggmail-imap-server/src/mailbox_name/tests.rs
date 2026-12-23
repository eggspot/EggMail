use super::{matches, of_client};

#[test]
fn the_inbox_has_one_name_however_it_is_written() {
    let cases = [("inbox", "INBOX"), ("InBox/Work", "INBOX/Work"), ("Inboxes", "Inboxes"), ("a/inbox", "a/inbox")];
    for (given, expected) in cases {
        assert_eq!(of_client(given).as_deref(), Some(expected));
    }
}

#[test]
fn patterns_match_like_in_rfc_3501() {
    let cases = [
        ("*", "a/b/c", true),
        ("%", "a", true),
        ("%", "a/b", false),
        ("a/%", "a/b", true),
        ("a/%", "a/b/c", false),
        ("a/*", "a/b/c", true),
        ("a/*", "a", false),
        ("%/c", "a/b/c", false),
        ("*c", "a/b/c", true),
        ("a*%c", "a/b/c", true),
        ("INBOX", "INBOX", true),
        ("", "", true),
        ("", "a", false),
        ("%", "", true),
        ("%日%", "x日本", true),
    ];
    for (pattern, name, expected) in cases {
        assert_eq!(matches(pattern, name), expected, "{pattern} on {name}");
    }
}

#[test]
fn a_hostile_pattern_is_checked_quickly() {
    let pattern = "*a".repeat(500);
    let name = "a".repeat(255) + "b";
    assert!(!matches(&pattern, &name));
    assert!(!matches(&"a".repeat(1_000_000), &name));
    assert!(matches(&"*%".repeat(1_000_000), &name));
}
