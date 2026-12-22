use eggmail_auth::spf::MacroKind::{DomainSpec, Explanation, ModifierValue};
use eggmail_auth::spf::{MacroContext, MacroKind, MacroString};

use crate::spf::support::ip;

const MAX_LENGTH: usize = 4096;

fn rfc_context(client_ip: &str) -> MacroContext {
    MacroContext {
        receiving_host: "mx.receiver.test".to_owned(),
        unix_time: 1_234_567_890,
        ..MacroContext::new(
            "strong-bad@email.example.com",
            "email.example.com",
            ip(client_ip),
            "mx.example.org",
        )
    }
}

fn context_of(sender: &str) -> MacroContext {
    MacroContext::new(sender, "example.com", ip("192.0.2.3"), "h.example")
}

fn expand(text: &str, kind: MacroKind, context: &MacroContext) -> String {
    let parsed = MacroString::parse(text, kind).unwrap_or_else(|error| panic!("{text:?}: {error}"));
    parsed.expand(context, MAX_LENGTH).expect("an expansion within the limit")
}

#[track_caller]
fn assert_expansions(kind: MacroKind, context: &MacroContext, cases: &[(&str, &str)]) {
    for (text, expected) in cases {
        assert_eq!(expand(text, kind, context), *expected, "{text}");
    }
}

#[test]
fn rfc_7208_section_7_4_macro_examples() {
    assert_expansions(
        Explanation,
        &rfc_context("192.0.2.3"),
        &[
            ("%{s}", "strong-bad@email.example.com"),
            ("%{o}", "email.example.com"),
            ("%{d}", "email.example.com"),
            ("%{d4}", "email.example.com"),
            ("%{d3}", "email.example.com"),
            ("%{d2}", "example.com"),
            ("%{d1}", "com"),
            ("%{dr}", "com.example.email"),
            ("%{d2r}", "example.email"),
            ("%{l}", "strong-bad"),
            ("%{l-}", "strong.bad"),
            ("%{lr}", "strong-bad"),
            ("%{lr-}", "bad.strong"),
            ("%{l1r-}", "strong"),
        ],
    );
}

#[test]
fn rfc_7208_section_7_4_domain_spec_examples() {
    assert_expansions(
        DomainSpec,
        &rfc_context("192.0.2.3"),
        &[
            ("%{ir}.%{v}._spf.%{d2}", "3.2.0.192.in-addr._spf.example.com"),
            ("%{lr-}.lp._spf.%{d2}", "bad.strong.lp._spf.example.com"),
            ("%{lr-}.lp.%{ir}.%{v}._spf.%{d2}", "bad.strong.lp.3.2.0.192.in-addr._spf.example.com"),
            ("%{ir}.%{v}.%{l1r-}.lp._spf.%{d2}", "3.2.0.192.in-addr.strong.lp._spf.example.com"),
            ("%{d2}.trusted-domains.example.net", "example.com.trusted-domains.example.net"),
        ],
    );
}

#[test]
fn ipv6_clients_are_expanded_as_nibbles() {
    let context = rfc_context("2001:db8::cb01");
    let nibbles = "1.0.b.c.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.8.b.d.0.1.0.0.2.ip6._spf.example.com";
    assert_expansions(DomainSpec, &context, &[("%{ir}.%{v}._spf.%{d2}", nibbles)]);
    assert_expansions(Explanation, &context, &[("%{c}", "2001:db8::cb01"), ("%{v}", "ip6")]);
}

#[test]
fn ipv4_mapped_clients_are_expanded_as_ipv4() {
    let context = rfc_context("::ffff:192.0.2.3");
    assert_expansions(Explanation, &context, &[("%{i}", "192.0.2.3"), ("%{v}", "in-addr")]);
}

#[test]
fn the_remaining_letters_come_from_the_session() {
    let unvalidated = rfc_context("192.0.2.3");
    assert_expansions(Explanation, &unvalidated, &[("%{p}", "unknown")]);
    let context = MacroContext { validated_domain: "mail.example.com".to_owned(), ..unvalidated };
    assert_expansions(
        Explanation,
        &context,
        &[
            ("%{h}", "mx.example.org"),
            ("%{p}", "mail.example.com"),
            ("%{r}", "mx.receiver.test"),
            ("%{t}", "1234567890"),
            ("%{c}", "192.0.2.3"),
        ],
    );
}

#[test]
fn escapes_stand_for_percent_signs_and_spaces() {
    assert_expansions(Explanation, &rfc_context("192.0.2.3"), &[("a%%b%_c%-d", "a%b c%20d")]);
}

#[test]
fn upper_case_letters_escape_the_value_for_urls() {
    let context = context_of("a b/c@example.com");
    let cases = [("%{S}", "a%20b%2Fc%40example.com"), ("%{L}", "a%20b%2Fc"), ("%{s}", "a b/c@example.com")];
    assert_expansions(Explanation, &context, &cases);
    let unreserved = context_of("a-b.c_d~e\u{e9}@example.com");
    assert_expansions(Explanation, &unreserved, &[("%{L}", "a-b.c_d~e%C3%A9")]);
}

#[test]
fn a_missing_local_part_becomes_postmaster() {
    for sender in ["@example.com", "example.com"] {
        let context = context_of(sender);
        assert_eq!(context.local_part, "postmaster", "{sender}");
        assert_eq!(context.sender, "postmaster@example.com", "{sender}");
        assert_eq!(context.sender_domain, "example.com", "{sender}");
    }
}

#[test]
fn several_delimiters_split_on_any_of_them() {
    let cases = [("%{l+-.}", "a.b.c.d"), ("%{lr+-.}", "d.c.b.a"), ("%{l2+-.}", "c.d")];
    assert_expansions(Explanation, &context_of("a+b-c.d@example.com"), &cases);
}

#[test]
fn a_part_count_above_the_number_of_parts_keeps_all_of_them() {
    let cases = [("%{d99}", "email.example.com"), ("%{d99999999999}", "email.example.com")];
    assert_expansions(Explanation, &rfc_context("192.0.2.3"), &cases);
}

#[test]
fn malformed_macro_strings_are_rejected() {
    let malformed =
        ["%", "%x", "%{", "%{}", "%{d", "%{x}", "%{d0}", "%{d.r}", "%{rd}", "%{d!}", "a b", "\u{e9}"];
    for text in malformed {
        let error = MacroString::parse(text, ModifierValue).expect_err(text);
        assert!(!error.to_string().is_empty(), "{text:?}");
    }
}

#[test]
fn a_domain_spec_ends_in_a_macro_or_a_top_label() {
    let valid = [
        "example.com",
        "example.com.",
        "%{d}",
        "_spf.%{d}",
        "%{d2}.example.com",
        "a.b-c.com",
        "x.1-2",
        "host.%{d}%%",
    ];
    for text in valid {
        assert!(MacroString::parse_domain_spec(text).is_ok(), "{text:?}");
    }

    let invalid = [
        "",
        "com",
        "example.123",
        "example.-com",
        "example.com-",
        "example.c_m",
        "%{c}.example.com",
        "%{r}.example.com",
        "%{t}.example.com",
        "exa mple.com",
    ];
    for text in invalid {
        assert!(MacroString::parse_domain_spec(text).is_err(), "{text:?}");
    }
}

#[test]
fn some_letters_are_only_for_explanations() {
    assert!(MacroString::parse("%{c} %{r} %{t}", Explanation).is_ok());
    for text in ["%{c}", "%{r}", "%{t}"] {
        assert!(MacroString::parse(text, ModifierValue).is_err(), "{text}");
    }
}

#[test]
fn a_macro_string_knows_whether_it_needs_the_validated_domain() {
    let validated = MacroString::parse_domain_spec("%{p}.example.com").expect("a valid domain-spec");
    assert!(validated.uses_validated_domain());
    let literal = MacroString::parse_domain_spec("example.com").expect("a valid domain-spec");
    assert!(!literal.uses_validated_domain());
    assert_eq!((literal.source(), literal.to_string().as_str()), ("example.com", "example.com"));
}

#[test]
fn an_expansion_above_the_limit_fails() {
    let macros = MacroString::parse(&"%{s}".repeat(100), Explanation).expect("a valid explanation");
    let context = rfc_context("192.0.2.3");
    assert_eq!(macros.expand(&context, 1000), None);
    assert!(macros.expand(&context, 100_000).is_some());
}

#[test]
fn a_domain_spec_expands_to_a_domain_name() {
    let context = rfc_context("192.0.2.3");
    let null_sender = MacroContext::new("@example.com", "x.example.com", ip("127.0.0.1"), "h");
    let cases = [
        ("%{ir}.%{v}._spf.%{d2}", &context, "3.2.0.192.in-addr._spf.example.com"),
        ("%{s}.example.com", &context, "strong-bad@email.example.com.example.com"),
        ("%{l}%{l}.example.com", &null_sender, "postmasterpostmaster.example.com"),
    ];
    for (text, context, expected) in cases {
        let spec = MacroString::parse_domain_spec(text).expect("a valid domain-spec");
        assert_eq!(spec.expand_domain(context, MAX_LENGTH).as_deref(), Some(expected), "{text}");
        assert_eq!(spec.expand_domain(context, 10), None, "{text}");
    }
}
