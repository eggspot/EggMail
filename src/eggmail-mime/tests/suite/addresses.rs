use eggmail_mime::{AddressItem, AddressList, CommonDomain, HeaderList, Mailbox, MimeAnomalies, MimeError, MimeLimits};
use eggmail_testkit::finishes_within_a_minute;

use crate::support::{crlf, mailbox};

fn mailboxes(value: &str) -> Vec<Mailbox> {
    AddressList::parse(value).mailboxes().cloned().collect()
}

fn only_mailbox(value: &str) -> Mailbox {
    let mut found = mailboxes(value);
    assert_eq!(found.len(), 1, "{value}");
    found.remove(0)
}

#[test]
fn a_plain_address_has_no_display_name() {
    let mailbox = only_mailbox("alice@example.com");
    assert!(mailbox.is_valid());
    assert_eq!(mailbox.display_name(), None);
    assert_eq!(mailbox.addr_spec(), "alice@example.com");
    assert_eq!(mailbox.domain(), Some("example.com"));
}

#[test]
fn display_names_are_read_from_phrases_quotes_comments_and_encoded_words() {
    let cases = [
        ("Alice Smith <alice@example.com>", "Alice Smith"),
        ("\"Smith, Alice\" <alice@example.com>", "Smith, Alice"),
        ("alice@example.com (Alice Smith)", "Alice Smith"),
        ("\"Alice \\\"Al\\\" Smith\" <alice@example.com>", "Alice \"Al\" Smith"),
        ("Alice (comment) Smith <alice@example.com>", "Alice Smith"),
        ("=?utf-8?Q?Alice_Sm=C3=AFth?= <alice@example.com>", "Alice Smïth"),
        ("\"=?utf-8?B?QWxpY2U=?=\" <alice@example.com>", "Alice"),
        ("=?utf-8?Q?Al?= =?utf-8?Q?ice?= <alice@example.com>", "Alice"),
        ("Alice S. Smith <alice@example.com>", "Alice S. Smith"),
        ("<alice@example.com> (Alice)", "Alice"),
    ];
    for (value, name) in cases {
        let mailbox = only_mailbox(value);
        assert!(mailbox.is_valid(), "{value}");
        assert_eq!(mailbox.display_name(), Some(name), "{value}");
        assert_eq!(mailbox.addr_spec(), "alice@example.com", "{value}");
    }
}

#[test]
fn commas_inside_quotes_and_comments_do_not_separate_mailboxes() {
    let found = mailboxes("\"Doe, John\" <john@example.com>, jane@example.org (Jane, the second), <bob@example.net>");
    let names: Vec<_> = found.iter().map(Mailbox::display_name).collect();
    assert_eq!(names, [Some("Doe, John"), Some("Jane, the second"), None]);
    assert_eq!(found[2].addr_spec(), "bob@example.net");
}

#[test]
fn groups_keep_their_members_and_may_be_empty() {
    let list =
        AddressList::parse("Team: a@example.com, \"B\" <b@example.org>;, c@example.net, undisclosed-recipients:;");
    let [AddressItem::Group(team), AddressItem::Mailbox(_), AddressItem::Group(empty)] = list.items() else {
        panic!("unexpected items: {:?}", list.items());
    };
    assert_eq!(team.name, "Team");
    assert_eq!(team.members.len(), 2);
    assert_eq!(team.members[1].display_name(), Some("B"));
    assert_eq!(empty.name, "undisclosed-recipients");
    assert!(empty.members.is_empty());
    assert_eq!(list.mailbox_count(), 3);
}

#[test]
fn an_obsolete_route_is_ignored() {
    let mailbox = only_mailbox("Route <@relay1.example,@relay2.example:user@example.com>");
    assert_eq!(mailbox.addr_spec(), "user@example.com");
    assert_eq!(mailbox.display_name(), Some("Route"));
}

#[test]
fn obsolete_blanks_around_dots_and_the_at_sign_are_dropped() {
    assert_eq!(only_mailbox("john . doe @ example . com").addr_spec(), "john.doe@example.com");
}

#[test]
fn a_quoted_local_part_is_kept() {
    let mailbox = only_mailbox("\"john smith\"@example.com");
    assert_eq!(mailbox.address().map(|address| address.local_part()), Some("\"john smith\""));
}

#[test]
fn a_name_without_angle_brackets_still_gives_the_address() {
    let mailbox = only_mailbox("Alice Smith alice@example.com");
    assert_eq!(mailbox.addr_spec(), "alice@example.com");
    assert_eq!(mailbox.display_name(), Some("Alice Smith"));
}

#[test]
fn a_second_angle_address_and_trailing_text_are_ignored_but_noted() {
    let cases = [
        "Alice <alice@example.com> <evil@example.org>",
        "<alice@example.com> trailing junk",
        "Alice <alice@example.com> \"quoted junk\"",
    ];
    for value in cases {
        let list = AddressList::parse(value);
        let addresses: Vec<_> = list.mailboxes().map(Mailbox::addr_spec).collect();
        assert_eq!(addresses, ["alice@example.com"], "{value}");
        assert!(list.anomalies().has_any(MimeAnomalies::INVALID_ADDRESS), "{value}");
    }
}

#[test]
fn a_missing_closing_angle_bracket_is_noted() {
    let list = AddressList::parse("Alice <alice@example.com");
    assert!(list.mailboxes().all(Mailbox::is_valid));
    assert_eq!(list.mailbox_count(), 1);
    assert!(list.anomalies().has_any(MimeAnomalies::INVALID_ADDRESS));
}

#[test]
fn invalid_addresses_are_kept_as_invalid_mailboxes() {
    for value in ["not an address", "@example.com", "user@", "user@@example.com", "<>"] {
        let list = AddressList::parse(value);
        assert!(list.anomalies().has_any(MimeAnomalies::INVALID_ADDRESS), "{value}");
        assert!(!list.mailboxes().any(Mailbox::is_valid), "{value}");
    }
}

#[test]
fn internationalized_addresses_are_read() {
    let mailbox = only_mailbox("用户 <用户@bücher.example>");
    assert_eq!(mailbox.display_name(), Some("用户"));
    assert_eq!(mailbox.domain(), Some("xn--bcher-kva.example"));
    assert!(mailbox.address().is_some_and(|address| address.is_international()));
}

#[test]
fn the_number_of_addresses_is_limited() {
    let value: Vec<String> = (0..5000).map(|i| format!("u{i}@example.com")).collect();
    let limits = MimeLimits { max_addresses: 100, ..MimeLimits::default() };
    let list = AddressList::parse_with(&value.join(", "), &limits);
    assert_eq!(list.items().len(), 100);
    assert!(list.anomalies().has_any(MimeAnomalies::TOO_MANY_ADDRESSES));
}

#[test]
fn pathological_values_are_parsed_in_linear_time() {
    finishes_within_a_minute(|| {
        for (piece, times) in
            [("(", 200_000), ("\"", 200_000), ("<", 200_000), (":", 200_000), ("a:", 100_000), ("a b ", 100_000)]
        {
            AddressList::parse(&piece.repeat(times));
        }

        AddressList::parse(&"\"a".repeat(100_000));
        AddressList::parse(&"a. ".repeat(100_000));
        let few = MimeLimits { max_addresses: 50, ..MimeLimits::default() };
        AddressList::parse_with(&"<a@b>,".repeat(100_000), &few);
    });
}

#[test]
fn a_folded_header_is_unfolded_first() {
    let raw = crlf("From: Alice\n <alice@example.com>,\n bob@example.net\n\n");
    let headers = HeaderList::parse(&raw);
    let list = AddressList::from_header(&headers[0], &MimeLimits::default());
    let names: Vec<_> = list.mailboxes().map(Mailbox::display_name).collect();
    assert_eq!(names, [Some("Alice"), None]);
}

#[test]
fn empty_values_give_an_empty_list() {
    for value in ["", "   ", ",,;;"] {
        assert!(AddressList::parse(value).is_empty(), "{value:?}");
    }
}

#[test]
fn the_common_domain_is_the_one_every_valid_mailbox_shares() {
    let single = |domain: &str| CommonDomain::Single(domain.to_owned());
    let several = |domain: &str| CommonDomain::Multiple(domain.to_owned());
    let cases = [
        ("news@bench.test", single("bench.test")),
        ("Tester <news@bench.test>", single("bench.test")),
        ("  Tester   <news@bench.test>  ", single("bench.test")),
        ("News@Bench.TEST", single("bench.test")),
        ("John Q. Public <john.public+tag@mail.example.co.uk>", single("mail.example.co.uk")),
        ("O'Brien <ob@example.com>", single("example.com")),
        ("a@example.com, b@example.com", single("example.com")),
        ("a@example.com, b@example.org", several("example.com")),
        ("Group: a@example.com, b@example.com;", single("example.com")),
        ("Group: a@example.com, b@example.org;", several("example.com")),
        ("Undisclosed:;", CommonDomain::NoValidMailbox),
        ("a@@example.com", CommonDomain::NoValidMailbox),
        ("a@example..com", CommonDomain::NoValidMailbox),
        ("a@[192.0.2.1]", single("[192.0.2.1]")),
        ("user@münchen.example", single("xn--mnchen-3ya.example")),
        ("", CommonDomain::NoValidMailbox),
    ];
    for (value, expected) in cases {
        assert_eq!(AddressList::parse(value).common_domain(), expected, "{value}");
    }
}

#[test]
fn a_name_is_kept_without_the_blanks_around_it() {
    for (name, kept) in [(" Lan\u{3000}", Some("Lan")), ("\u{a0}", None), ("Lan\u{3000}Phạm", Some("Lan\u{3000}Phạm"))]
    {
        let mailbox = Mailbox::create(Some(name), "lan@example.com").unwrap();
        assert_eq!(mailbox.display_name(), kept);
        let written = mailbox.to_header_value(false).unwrap();
        assert_eq!(only_mailbox(&written).display_name(), kept, "{written}");
    }
}

#[test]
fn display_names_are_quoted_only_when_they_must_be() {
    let cases = [
        (Some("Alice"), "Alice <alice@example.com>"),
        (Some("Alice Smith"), "Alice Smith <alice@example.com>"),
        (Some("Smith, Alice"), "\"Smith, Alice\" <alice@example.com>"),
        (Some("Say \"hi\""), "\"Say \\\"hi\\\"\" <alice@example.com>"),
        (None, "alice@example.com"),
    ];
    for (name, expected) in cases {
        assert_eq!(mailbox(name, "alice@example.com").to_header_value(false).as_deref(), Ok(expected));
    }
}

#[test]
fn a_non_ascii_display_name_is_encoded_unless_utf8_is_allowed() {
    let renee = mailbox("Renée Müller", "renee@example.com");
    let encoded = renee.to_header_value(false).expect("an encoded name");
    assert!(encoded.is_ascii());
    assert_eq!(only_mailbox(&encoded).display_name(), Some("Renée Müller"));
    assert_eq!(renee.to_header_value(true).as_deref(), Ok("Renée Müller <renee@example.com>"));
}

#[test]
fn any_display_name_reads_back_as_it_was_written() {
    let names = [
        "Plain",
        "With, comma",
        "Quote \" and \\",
        "Résumé",
        "世界",
        "=?fake?Q?x?=",
        "semi;colon",
        "angle <x>",
        "(paren)",
    ];
    for name in names {
        for allow_utf8 in [false, true] {
            let written = mailbox(name, "user@example.com").to_header_value(allow_utf8).expect(name);
            let read = only_mailbox(&written);
            assert_eq!(read.display_name(), Some(name), "{written}");
            assert_eq!(read.addr_spec(), "user@example.com", "{written}");
        }
    }
}

#[test]
fn a_display_name_cannot_inject_a_header() {
    for name in ["evil\r\nBcc: x@example.com", "evil\nname", "nul\0name"] {
        let result = mailbox(name, "alice@example.com").to_header_value(false);
        assert!(matches!(result, Err(MimeError::HeaderInjection(_))), "{name:?}");
    }
}

#[test]
fn an_international_local_part_needs_utf8_headers() {
    let mailbox = Mailbox::parse("用户@example.com").expect("a valid mailbox");
    assert!(matches!(mailbox.to_header_value(false), Err(MimeError::CannotBuild(_))));
    assert_eq!(mailbox.to_header_value(true).as_deref(), Ok("用户@example.com"));
}

#[test]
fn one_mailbox_is_parsed_only_from_exactly_one_valid_mailbox() {
    assert_eq!(Mailbox::parse("A <a@example.com>").as_ref().and_then(Mailbox::display_name), Some("A"));
    assert_eq!(Mailbox::parse("a@example.com, b@example.com"), None);
    assert_eq!(Mailbox::parse("garbage"), None);
    assert!(Mailbox::create(Some("x"), "garbage").is_err());
}
