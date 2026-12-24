use eggmail_auth::public_suffixes::{BUNDLED_LIST, PrivateDomains, PublicSuffixList};

fn bundled() -> &'static PublicSuffixList {
    PublicSuffixList::bundled()
}

#[track_caller]
fn assert_organizational_domains(cases: &[(&str, &str)]) {
    for (domain, expected) in cases {
        assert_eq!(bundled().organizational_domain(domain), *expected, "{domain:?}");
    }
}

#[test]
fn the_bundled_list_knows_its_date_and_has_all_its_rules() {
    let shape = bundled().version().map(|version| version.replace(|c: char| c.is_ascii_digit(), "0"));
    assert_eq!(shape.as_deref(), Some("0000-00-00_00-00-00_UTC"));
    assert!(bundled().rule_count() > 8000, "{} rules", bundled().rule_count());
}

#[test]
fn the_bundled_list_keeps_its_license_header_and_both_sections() {
    let required = [
        "Mozilla Public",
        "https://mozilla.org/MPL/2.0/",
        "===BEGIN ICANN DOMAINS===",
        "===END ICANN DOMAINS===",
        "===BEGIN PRIVATE DOMAINS===",
        "===END PRIVATE DOMAINS===",
    ];
    for text in required {
        assert!(BUNDLED_LIST.contains(text), "{text}");
    }
}

#[test]
fn the_organizational_domain_is_one_label_below_the_public_suffix() {
    assert_organizational_domains(&[
        ("example.com", "example.com"),
        ("www.example.com", "example.com"),
        ("a.b.c.example.com", "example.com"),
        ("EXAMPLE.COM", "example.com"),
        ("www.Example.Com.", "example.com"),
        ("example.co.uk", "example.co.uk"),
        ("www.example.co.uk", "example.co.uk"),
        ("mail.eu.example.co.uk", "example.co.uk"),
        ("example.com.cn", "example.com.cn"),
        ("deep.sub.example.com.cn", "example.com.cn"),
        ("example.de", "example.de"),
        ("foo.example.jp", "example.jp"),
        ("example.invalidtld", "example.invalidtld"),
        ("a.b.example.invalidtld", "example.invalidtld"),
    ]);
}

#[test]
fn a_public_suffix_is_its_own_organizational_domain() {
    for suffix in ["com", "co.uk", "com.cn", "uk"] {
        assert_organizational_domains(&[(suffix, suffix)]);
        assert!(bundled().is_public_suffix(suffix), "{suffix}");
    }
}

#[test]
fn wildcard_and_exception_rules_are_applied() {
    assert_organizational_domains(&[
        ("a.b.ck", "a.b.ck"),
        ("x.a.b.ck", "a.b.ck"),
        ("b.ck", "b.ck"),
        ("www.ck", "www.ck"),
        ("sub.www.ck", "www.ck"),
        ("a.x.kobe.jp", "a.x.kobe.jp"),
        ("b.a.x.kobe.jp", "a.x.kobe.jp"),
        ("city.kobe.jp", "city.kobe.jp"),
        ("mail.city.kobe.jp", "city.kobe.jp"),
    ]);
    let suffixes = [("a.b.ck", "b.ck"), ("www.ck", "ck"), ("sub.www.ck", "ck"), ("city.kobe.jp", "kobe.jp")];
    for (domain, suffix) in suffixes {
        assert_eq!(bundled().public_suffix(domain).as_deref(), Some(suffix), "{domain}");
    }

    assert!(bundled().is_public_suffix("x.kobe.jp"));
    assert!(!bundled().is_public_suffix("www.ck"));
}

#[test]
fn the_private_section_is_part_of_the_bundled_list() {
    assert_organizational_domains(&[
        ("foo.github.io", "foo.github.io"),
        ("bar.foo.github.io", "foo.github.io"),
        ("github.io", "github.io"),
        ("mine.blogspot.com", "mine.blogspot.com"),
        ("x.mine.blogspot.com", "mine.blogspot.com"),
        ("app.appspot.com", "app.appspot.com"),
    ]);
}

#[test]
fn the_private_section_can_be_excluded() {
    let icann_only = PublicSuffixList::parse(BUNDLED_LIST, PrivateDomains::Excluded);
    assert_eq!(icann_only.organizational_domain("foo.github.io"), "github.io");
    assert_eq!(icann_only.public_suffix("a.co.uk").as_deref(), Some("co.uk"));
    assert!(icann_only.rule_count() < bundled().rule_count());
}

#[test]
fn internationalized_names_are_compared_in_their_ascii_form() {
    assert_organizational_domains(&[
        ("www.食狮.com.cn", "xn--85x722f.com.cn"),
        ("bücher.de", "xn--bcher-kva.de"),
        ("www.xn--85x722f.com.cn", "xn--85x722f.com.cn"),
    ]);
}

#[test]
fn an_unusable_name_is_returned_in_lower_case_and_has_no_suffix() {
    let long = format!("{}.example.com", "a".repeat(64));
    for (domain, expected) in
        [("", ""), ("   ", ""), ("..", "."), ("A..B.com", "a..b.com"), (long.as_str(), long.as_str())]
    {
        assert_organizational_domains(&[(domain, expected)]);
        assert_eq!(bundled().public_suffix(domain), None, "{domain:?}");
        assert!(!bundled().is_public_suffix(domain), "{domain:?}");
    }
}

#[test]
fn two_names_belong_together_when_their_organizational_domain_is_the_same() {
    let cases = [
        ("mail.example.com", "www.example.com", true),
        ("example.com", "example.org", false),
        ("a.github.io", "b.github.io", false),
        ("a.co.uk", "b.co.uk", false),
    ];
    for (first, second, expected) in cases {
        let belong_together = bundled().have_same_organizational_domain(first, second);
        assert_eq!(belong_together, expected, "{first} and {second}");
    }
}

#[test]
fn a_small_list_shows_what_each_kind_of_rule_means() {
    let text = "\
// test list
// ===BEGIN ICANN DOMAINS===
test
*.wild.test
!keep.wild.test
sub.example // trailing comment
// ===END ICANN DOMAINS===
// ===BEGIN PRIVATE DOMAINS===
hosted.example
// ===END PRIVATE DOMAINS===
";
    let list = PublicSuffixList::parse(text, PrivateDomains::Included);
    assert_eq!(list.rule_count(), 5);
    let cases = [
        ("x.y.a.test", "a.test"),
        ("a.wild.test", "a.wild.test"),
        ("c.b.a.wild.test", "b.a.wild.test"),
        ("z.keep.wild.test", "keep.wild.test"),
        ("y.x.sub.example", "x.sub.example"),
        ("www.me.hosted.example", "me.hosted.example"),
        ("www.other.example", "other.example"),
    ];
    for (domain, expected) in cases {
        assert_eq!(list.organizational_domain(domain), expected, "{domain}");
    }
}
