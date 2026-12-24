use std::net::IpAddr;

use eggmail_dns::names::{
    is_same_or_below, is_valid, normalize, parent, reverse_lookup_name, reversed_in_zone, tlsa_name,
};

fn ip(text: &str) -> IpAddr {
    text.parse().expect("an IP address")
}

#[test]
fn names_are_normalized() {
    let cases = [
        ("Example.COM", "example.com"),
        ("example.com.", "example.com"),
        ("_dmarc.Example.com", "_dmarc.example.com"),
        ("", ""),
        (".", ""),
        ("bücher.example", "xn--bcher-kva.example"),
        ("BÜCHER.Example.", "xn--bcher-kva.example"),
        ("xn--bcher-kva.example", "xn--bcher-kva.example"),
        ("日本語.jp", "xn--wgv71a119e.jp"),
    ];
    for (name, expected) in cases {
        assert_eq!(normalize(name).as_deref(), Some(expected), "{name}");
    }
}

#[test]
fn invalid_names_are_refused() {
    let long_label = format!("{}.example", "a".repeat(64));
    let long_punycode = format!("{}.example", "ü".repeat(60));
    let long_name = vec!["abcdefghi"; 26].join(".");
    let huge = "a".repeat(100_000);
    let names = [
        "a..b",
        "..",
        ".a",
        "a b",
        "a\tb",
        "a\\.b",
        "example.com..",
        "bad\0name",
        &long_label,
        &long_punycode,
        &long_name,
        &huge,
    ];
    for name in names {
        assert!(!is_valid(name), "{}", &name[..name.len().min(80)]);
    }

    assert!(is_valid(&format!("{}.example", "a".repeat(63))));
}

#[test]
fn a_name_is_below_another_only_at_a_label_boundary() {
    let cases = [
        ("example.com", "example.com", true),
        ("mail.example.com", "example.com", true),
        ("MAIL.Example.com.", "EXAMPLE.COM", true),
        ("a.b.example.com", "b.example.com", true),
        ("badexample.com", "example.com", false),
        ("example.com", "mail.example.com", false),
        ("example.com", "", true),
        ("example.com", ".", true),
        ("example.org", "example.com", false),
        ("a b", "example.com", false),
    ];
    for (name, ancestor, expected) in cases {
        assert_eq!(is_same_or_below(name, ancestor), expected, "{name} below {ancestor}");
    }
}

#[test]
fn the_parent_lacks_the_first_label() {
    let cases = [("mail.Example.com", Some("example.com")), ("com", Some("")), ("", None), ("bad name", None)];
    for (name, expected) in cases {
        assert_eq!(parent(name).as_deref(), expected, "{name}");
    }
}

#[test]
fn addresses_are_reversed_for_lookups() {
    assert_eq!(reverse_lookup_name(ip("1.2.3.4")), "4.3.2.1.in-addr.arpa");
    assert_eq!(reverse_lookup_name(ip("::ffff:1.2.3.4")), "4.3.2.1.in-addr.arpa");
    assert_eq!(reversed_in_zone(ip("1.2.3.4"), "zen.example.org"), "4.3.2.1.zen.example.org");
    assert_eq!(reversed_in_zone(ip("1.2.3.4"), ""), "4.3.2.1");
    let of_rfc_3596 = "b.a.9.8.7.6.5.0.4.0.0.0.3.0.0.0.2.0.0.0.1.0.0.0.0.0.0.0.1.2.3.4.ip6.arpa";
    assert_eq!(reverse_lookup_name(ip("4321:0:1:2:3:4:567:89ab")), of_rfc_3596);
    assert_eq!(reverse_lookup_name(ip("::1")), format!("1.{}ip6.arpa", "0.".repeat(31)));
}

#[test]
fn tlsa_names_carry_the_port() {
    assert_eq!(tlsa_name("Mail.Example.com.", 25).as_deref(), Some("_25._tcp.mail.example.com"));
    assert_eq!(tlsa_name("bad name", 25), None);
}
