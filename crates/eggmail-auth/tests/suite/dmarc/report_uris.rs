use eggmail_auth::dmarc::ReportUri;

#[test]
fn mail_addresses_can_carry_a_size_limit() {
    let cases = [
        ("mailto:a@example.com", "a@example.com", None),
        ("MAILTO:a@example.com", "a@example.com", None),
        ("mailto:a@example.com!100", "a@example.com", Some(100)),
        ("mailto:a@example.com!10k", "a@example.com", Some(10 << 10)),
        ("mailto:a@example.com!10K", "a@example.com", Some(10 << 10)),
        ("mailto:a@example.com!2g", "a@example.com", Some(2 << 30)),
        ("mailto:a@example.com!1t", "a@example.com", Some(1 << 40)),
        ("mailto:a@example.com?subject=Reports", "a@example.com", None),
        ("mailto:a%2Bb@example.com", "a+b@example.com", None),
        ("mailto:a@example.com!999999999999999t", "a@example.com", Some(u64::MAX)),
    ];
    for (text, address, max_size) in cases {
        let uri = ReportUri::parse(text).expect(text);
        assert_eq!(uri.mail_address.as_ref().map(|address| address.as_str()), Some(address), "{text}");
        assert_eq!(uri.max_size, max_size, "{text}");
        assert_eq!((uri.is_mailbox(), uri.mail_domain()), (true, Some("example.com")), "{text}");
    }
}

#[test]
fn unusable_uris_are_rejected() {
    let unusable = [
        "",
        "  ",
        "a@example.com",
        "mailto:",
        "mailto:nodomain",
        "mailto:a@example.com!",
        "mailto:a@example.com!x",
        ":foo",
        "1x:foo",
        "ht tp://x",
        "https:",
    ];
    for text in unusable {
        assert_eq!(ReportUri::parse(text), None, "{text:?}");
    }
}
