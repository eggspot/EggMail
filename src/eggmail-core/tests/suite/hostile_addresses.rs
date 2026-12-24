use eggmail_core::EmailAddress;
use eggmail_testkit::Random;

const HOSTILE: [&str; 38] = [
    "a@b.test\r\nRCPT TO:<evil@x.test>",
    "a@b.test\nRCPT TO:<evil@x.test>",
    "a@b.test\rRCPT TO:<evil@x.test>",
    "a\r\n@b.test",
    "\"a\r\nRCPT TO:<evil@x.test>\"@b.test",
    "\"a\nb\"@b.test",
    "\"a\rb\"@b.test",
    "\"a\\\r\n\"@b.test",
    "\"a\0b\"@b.test",
    "a\0@b.test",
    "a@b\0.test",
    "a@b.test\0",
    "a@b.test>",
    "<a@b.test>",
    "a@b.test, c@d.test",
    "a@b.test c@d.test",
    "a@b.test;c@d.test",
    "a b@c.test",
    "a@b.test\t",
    "a@b .test",
    "\ta@b.test",
    "a@b.test\u{85}",
    "a@b.test\u{2028}RCPT TO:<evil@x.test>",
    "a@b.test\u{2029}",
    "a@b.test\u{7f}",
    "a@b.test\u{1}",
    "a@b.test\u{1b}[31m",
    "a@[127.0.0.1\r\n]",
    "a@[IPv6:::1\r\n]",
    "a@b.test%0d%0aRCPT TO:<evil@x.test>",
    "a@@b.test",
    "@",
    "a@b@c.test",
    "\"\"@b.test@c.test",
    "a@b.test\u{202e}",
    "a\u{202e}@b.test",
    "\"a\u{2028}b\"@b.test",
    "a@b\u{ff0e}test\r\n",
];

#[test]
fn text_that_could_carry_a_command_or_a_second_address_is_not_an_address() {
    for text in HOSTILE {
        assert!(EmailAddress::parse(text, false).is_err(), "{text:?}");
        assert!(EmailAddress::parse(text, true).is_err(), "{text:?}");
        assert!(EmailAddress::parse_domain(text, true).is_err(), "{text:?}");
    }
}

#[test]
fn whatever_parses_is_safe_on_one_command_line() {
    const ALPHABET: &str = "ab.@\"\\<>\r\n\0 \t;,:[]!#%&'*+-/=?^_`{|}~é\u{2028}\u{85}";
    let mut random = Random::new(20_261_016);
    let mut parsed = 0;
    for _ in 0..20_000 {
        let length = random.in_range(1..24);
        let text = random.text(ALPHABET, length);
        let Ok(address) = EmailAddress::parse(&text, true) else {
            continue;
        };
        parsed += 1;
        let breaks_a_line = |c: char| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}');
        assert!(!address.as_str().contains(breaks_a_line), "{text:?}");
        assert!(!address.domain().contains([' ', '<', '>', '"', ',', ';', '@']), "{text:?}");
        if !address.local_part().starts_with('"') {
            let separators = [' ', '<', '>', ',', ';', '@', ':', '"', '\\'];
            assert!(!address.local_part().contains(separators), "{text:?}");
        }
    }

    assert!(parsed > 0, "the generator never made a valid address");
}

#[test]
fn special_characters_are_allowed_only_between_closed_quotes() {
    let address = EmailAddress::parse("\"a>b c\"@example.org", false).expect("a quoted local part");
    assert_eq!((address.local_part(), address.domain()), ("\"a>b c\"", "example.org"));
    for text in ["a>b c@example.org", "\"abc@example.org", "\"abc\"def@example.org"] {
        assert!(EmailAddress::parse(text, false).is_err(), "{text}");
    }
}

#[test]
fn an_emoji_is_a_character_of_a_local_part_only_with_smtputf8() {
    assert!(EmailAddress::parse("a\u{1F600}@b.test", true).is_ok());
    assert!(EmailAddress::parse("a\u{1F600}@b.test", false).is_err());
}

#[test]
fn local_parts_in_any_script_are_accepted_with_smtputf8_and_refused_without() {
    let addresses = [
        "\u{7528}\u{6237}@example.org",
        "\u{5d3}\u{5d5}\u{5d0}\u{5dc}@example.org",
        "\u{645}\u{633}\u{62a}\u{62e}\u{62f}\u{645}@example.org",
        "\u{645}\u{6cc}\u{200c}\u{62e}\u{648}\u{627}\u{647}\u{645}@example.org",
        "\u{fc}\u{f1}\u{ee}@example.org",
        "a\u{200e}b@example.org",
        "\"\u{7528} \u{6237}\"@example.org",
    ];
    for text in addresses {
        assert!(EmailAddress::parse(text, true).expect(text).requires_smtp_utf8());
        assert!(EmailAddress::parse(text, false).is_err(), "{text}");
    }
}

#[test]
fn embedding_controls_and_separators_are_refused_plain_and_quoted() {
    let refused = "\u{202a}\u{202b}\u{202c}\u{202d}\u{202e}\u{2066}\u{2067}\u{2068}\u{2069}\u{2028}\u{2029}";
    for c in refused.chars() {
        assert!(EmailAddress::parse(&format!("a{c}b@example.org"), true).is_err(), "{c:?}");
        assert!(EmailAddress::parse(&format!("\"a{c}b\"@example.org"), true).is_err(), "{c:?}");
    }
}
