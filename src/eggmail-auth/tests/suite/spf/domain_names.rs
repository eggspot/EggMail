use eggmail_auth::spf::domain_names::normalize_expanded;
use eggmail_testkit::finishes_within_a_minute;

#[test]
fn an_expanded_name_is_lower_cased_and_loses_one_trailing_dot() {
    assert_eq!(normalize_expanded("Mail.Example.COM.").as_deref(), Some("mail.example.com"));
}

#[test]
fn an_expanded_name_with_a_bad_label_is_rejected() {
    let (long, too_long) = ("a".repeat(300), format!("{}.com", "a".repeat(64)));
    for name in ["a..b.com", ".", "", "a b.com", "caf\u{e9}.com", &long, &too_long] {
        assert_eq!(normalize_expanded(name), None, "{name:?}");
    }
}

#[test]
fn a_long_expanded_name_keeps_whole_labels_from_the_right() {
    for (label, count) in [("abcdefghi.", 30), ("abc.", 100)] {
        let expanded = format!("{}com", label.repeat(count));
        let domain = normalize_expanded(&expanded).expect("a name that can be cut");
        assert!(domain.len() <= 253 && domain.len() + label.len() > 253, "{domain}");
        assert!(domain.starts_with(label) && expanded.ends_with(&domain), "{domain}");
    }
}

#[test]
fn a_name_of_exactly_253_characters_is_kept_and_a_longer_one_is_cut() {
    let label = "a".repeat(63);
    let longest = format!("{label}.{label}.{label}.{}", "b".repeat(61));
    assert_eq!(longest.len(), 253);
    assert_eq!(normalize_expanded(&longest).as_ref(), Some(&longest));
    assert_eq!(normalize_expanded(&format!("x.{longest}")).as_ref(), Some(&longest));
}

#[test]
fn cutting_a_name_of_very_many_labels_is_quick() {
    let expanded = format!("{}com", "a.".repeat(500_000));
    finishes_within_a_minute(move || {
        for _ in 0..100 {
            assert!(normalize_expanded(&expanded).is_some_and(|domain| domain.len() <= 253));
        }
    });
}
