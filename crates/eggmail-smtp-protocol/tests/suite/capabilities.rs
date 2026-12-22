use eggmail_smtp_protocol::Capabilities;

#[test]
fn offered_extensions_read_back_the_same() {
    let capabilities = Capabilities {
        pipelining: true,
        eight_bit_mime: true,
        binary_mime: true,
        enhanced_status_codes: true,
        start_tls: true,
        smtp_utf8: true,
        chunking: true,
        delivery_reports: true,
        require_tls: true,
        max_message_size: Some(26_214_400),
        auth_mechanisms: vec!["PLAIN".to_owned(), "LOGIN".to_owned()],
    };
    for capabilities in [capabilities, Capabilities::default()] {
        let lines = capabilities.ehlo_lines("mx.example.com greets you".to_owned());
        assert_eq!(lines[0], "mx.example.com greets you");
        assert_eq!(Capabilities::parse(lines[1..].iter().map(String::as_str)), capabilities);
    }
}

#[test]
fn a_size_without_a_usable_limit_means_no_limit() {
    let cases = [
        ("SIZE", Some(0)),
        ("SIZE 0", Some(0)),
        ("size 1000", Some(1000)),
        ("SIZE -5", Some(0)),
        ("SIZE many", Some(0)),
        ("SIZED 5", None),
        ("", None),
    ];
    for (line, expected) in cases {
        assert_eq!(Capabilities::parse([line]).max_message_size, expected, "{line:?}");
    }

    let unlimited = Capabilities { max_message_size: Some(0), ..Capabilities::default() };
    assert_eq!(unlimited.ehlo_lines("mx".to_owned()), ["mx", "SIZE"]);
}

#[test]
fn both_spellings_of_the_auth_extension_are_read() {
    for lines in [vec!["AUTH plain LOGIN"], vec!["AUTH=PLAIN LOGIN"], vec!["AUTH PLAIN  LOGIN", "AUTH=PLAIN"]] {
        assert_eq!(Capabilities::parse(lines.iter().copied()).auth_mechanisms, ["PLAIN", "LOGIN"], "{lines:?}");
    }
}
