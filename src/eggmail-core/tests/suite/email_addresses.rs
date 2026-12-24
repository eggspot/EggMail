use eggmail_core::EmailAddress;

#[test]
fn valid_addresses_are_split_and_the_domain_is_lower_cased() {
    let cases = [
        ("user@example.com", "user", "example.com"),
        ("first.last+tag@Example.COM", "first.last+tag", "example.com"),
        ("\"quoted local\"@example.org", "\"quoted local\"", "example.org"),
        ("user@[192.0.2.1]", "user", "[192.0.2.1]"),
        ("user@[IPv6:2001:db8::1]", "user", "[IPv6:2001:db8::1]"),
        ("three@shared-domain.example.", "three", "shared-domain.example"),
        ("a_b@host_name.example", "a_b", "host_name.example"),
        ("a@b", "a", "b"),
    ];
    for (text, local_part, domain) in cases {
        let address = EmailAddress::parse(text, false).expect(text);
        assert_eq!((address.local_part(), address.domain()), (local_part, domain));
    }
}

#[test]
fn invalid_addresses_are_refused() {
    let long_label = format!("user@a{}.com", "b".repeat(70));
    let long_local_part = format!("{}@example.com", "a".repeat(65));
    let cases = [
        "",
        "nodomain",
        "@example.com",
        "user@",
        "a..b@example.com",
        ".a@example.com",
        "a.@example.com",
        "us er@example.com",
        "user@exa mple.com",
        "user@-bad.com",
        "user@..",
        "user@.",
        "user@a..b",
        "user@[999.1.1.1]",
        "user@[1.2.3]",
        "user@[2001:db8::1]",
        &long_label,
        &long_local_part,
    ];
    for text in cases {
        assert!(EmailAddress::parse(text, false).is_err(), "{text}");
        assert!(EmailAddress::parse(text, true).is_err(), "{text}");
    }
}

#[test]
fn a_local_part_of_64_characters_is_the_longest() {
    assert!(EmailAddress::parse(&format!("{}@example.com", "a".repeat(64)), false).is_ok());
}

#[test]
fn non_ascii_needs_utf8_and_the_domain_is_held_as_an_a_label() {
    assert!(EmailAddress::parse("üser@example.com", false).is_err());
    assert!(EmailAddress::parse("user@bücher.example", false).is_err());
    let address = EmailAddress::parse("üser@bücher.example", true).expect("an internationalized address");
    assert!(address.is_international());
    assert_eq!(address.domain(), "xn--bcher-kva.example");
}

#[test]
fn only_a_non_ascii_local_part_requires_smtputf8() {
    let cases = [
        ("user@example.org", false, false),
        ("user@bücher.example", true, false),
        ("üser@example.org", true, true),
        ("üser@bücher.example", true, true),
    ];
    for (text, international, requires_smtp_utf8) in cases {
        let address: EmailAddress = text.parse().expect(text);
        assert_eq!(address.is_international(), international, "{text}");
        assert_eq!(address.requires_smtp_utf8(), requires_smtp_utf8, "{text}");
        assert_eq!(address.as_str().is_ascii(), !requires_smtp_utf8, "{text}");
    }

    assert!(!EmailAddress::null().requires_smtp_utf8());
}

#[test]
fn the_null_path_is_written_as_empty_brackets() {
    let null = EmailAddress::null();
    assert!(null.is_null());
    assert_eq!(null.to_path(), "<>");
    assert_eq!((null.local_part(), null.domain()), ("", ""));
}

#[test]
fn reading_only_the_domain_agrees_with_the_full_parse() {
    let texts = [
        "user@example.com",
        "User.Name@Example.COM",
        "\"quoted local\"@example.org",
        "user@[192.0.2.1]",
        "user@EXAMPLE.com.",
        "jürgen@example.com",
        "user@bücher.example",
        "UPPER@LOWER.test",
        "",
        "nodomain",
        "a..b@example.com",
        "user@..",
        "user@[999.1.1.1]",
    ];
    for text in texts {
        for allow_utf8 in [true, false] {
            let full = EmailAddress::parse(text, allow_utf8).map(|address| address.domain().to_owned());
            let domain_only = EmailAddress::parse_domain(text, allow_utf8).map(|domain| domain.into_owned());
            assert_eq!(full, domain_only, "{text}");
        }
    }
}
