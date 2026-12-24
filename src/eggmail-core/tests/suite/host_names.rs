use eggmail_core::host_names::normalize;
use eggmail_testkit::Random;

#[test]
fn host_names_are_normalized() {
    let cases = [
        ("Mail.Example.COM.", "mail.example.com"),
        (" example.com ", "example.com"),
        ("localhost", "localhost"),
        ("münchen.example", "xn--mnchen-3ya.example"),
        ("1.example", "1.example"),
    ];
    for (name, expected) in cases {
        assert_eq!(normalize(name).as_deref(), Some(expected), "{name}");
    }
}

#[test]
fn addresses_and_names_no_host_can_have_are_refused() {
    let (long_label, long_name) = ("a".repeat(64), vec!["abcdefghi"; 26].join("."));
    let names = [
        "",
        ".",
        "a..b",
        "exa mple.com",
        "example.com/../x",
        "example.com:8443",
        "user@example.com",
        "_dmarc.example.com",
        "-a.example",
        "a-.example",
        "192.0.2.1",
        "127.1",
        "2130706433",
        "0x7f000001",
        "::1",
        "[::1]",
        "*.example.com",
        "example\u{FFFD}.com",
        "example.com\r\nHost: evil",
        &long_label,
        &long_name,
    ];
    for name in names {
        assert_eq!(normalize(name), None, "{name}");
    }
}

#[test]
fn a_normalized_name_stays_as_it_is() {
    let mut random = Random::new(9);
    let mut accepted = 0;
    for _ in 0..4000 {
        let length = random.below(30);
        let name = random.text("abcXYZ019.-_ \t:/@ü中😀\0*", length);
        if let Some(host) = normalize(&name) {
            accepted += 1;
            assert!(host.len() <= 253 && !host.contains(".-") && !host.contains("-."), "{host}");
            assert!(host.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b".-".contains(&b)));
            assert_eq!(normalize(&host), Some(host));
        }
    }

    assert!(accepted > 50, "{accepted}");
}
