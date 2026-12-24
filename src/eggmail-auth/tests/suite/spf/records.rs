use eggmail_auth::spf::SpfStatus::{Fail, Neutral, Pass, SoftFail};
use eggmail_auth::spf::{MacroString, Mechanism, PrefixLengths, SpfRecord, is_spf_record};

const MAX_LENGTH: usize = 4096;

fn parse(text: &str) -> SpfRecord {
    SpfRecord::parse(text, MAX_LENGTH).unwrap_or_else(|error| panic!("{text:?}: {error}"))
}

fn only_mechanism(text: &str) -> Mechanism {
    let mut directives = parse(text).directives;
    assert_eq!(directives.len(), 1, "{text:?}");
    directives.remove(0).mechanism
}

fn spec(text: &str) -> MacroString {
    MacroString::parse_domain_spec(text).expect("a valid domain-spec")
}

const EXACT: PrefixLengths = PrefixLengths { ipv4: 32, ipv6: 128 };

#[test]
fn every_kind_of_mechanism_is_read() {
    let record = parse(
        "v=spf1 all include:a.example a a:b.example mx mx:c.example/24//64 ptr ptr:d.example \
         ip4:192.0.2.0/24 ip6:2001:db8::/32 exists:%{i}.e.example",
    );
    let mechanisms: Vec<Mechanism> = record.directives.iter().map(|directive| directive.mechanism.clone()).collect();
    let expected = [
        Mechanism::All,
        Mechanism::Include(spec("a.example")),
        Mechanism::A(None, EXACT),
        Mechanism::A(Some(spec("b.example")), EXACT),
        Mechanism::Mx(None, EXACT),
        Mechanism::Mx(Some(spec("c.example")), PrefixLengths { ipv4: 24, ipv6: 64 }),
        Mechanism::Ptr(None),
        Mechanism::Ptr(Some(spec("d.example"))),
        Mechanism::Ip4("192.0.2.0".parse().expect("an IPv4 address"), 24),
        Mechanism::Ip6("2001:db8::".parse().expect("an IPv6 address"), 32),
        Mechanism::Exists(spec("%{i}.e.example")),
    ];
    assert_eq!(mechanisms, expected);
    assert!(record.has_all_mechanism());
}

#[test]
fn qualifiers_decide_the_status_of_a_match() {
    let record = parse("v=spf1 +a -a ~a ?a a");
    let statuses: Vec<_> = record.directives.iter().map(|directive| directive.status_on_match).collect();
    assert_eq!(statuses, [Pass, Fail, SoftFail, Neutral, Pass]);
}

#[test]
fn prefix_lengths_can_be_given_for_either_address_family() {
    for (text, ipv4, ipv6) in [("v=spf1 a//48", 32, 48), ("v=spf1 a/20", 20, 128), ("v=spf1 a/24//64", 24, 64)] {
        assert_eq!(only_mechanism(text), Mechanism::A(None, PrefixLengths { ipv4, ipv6 }), "{text}");
    }

    let single_address = Mechanism::Ip6("2001:db8::1".parse().expect("an IPv6 address"), 128);
    assert_eq!(only_mechanism("v=spf1 ip6:2001:db8::1"), single_address);
}

#[test]
fn modifiers_are_collected() {
    let record = parse("v=spf1 a redirect=_spf.example.com exp=why.example.com custom=value other-mod=%{d}");
    assert_eq!(record.redirect, Some(spec("_spf.example.com")));
    assert_eq!(record.explanation, Some(spec("why.example.com")));
    let unknown: Vec<_> =
        record.unknown_modifiers.iter().map(|modifier| (modifier.name.as_str(), modifier.value.as_str())).collect();
    assert_eq!(unknown, [("custom", "value"), ("other-mod", "%{d}")]);
    assert!(!record.has_all_mechanism());
}

#[test]
fn a_record_starts_with_its_version() {
    for text in ["v=spf1", "V=SPF1 -all", "v=spf1 ", "v=spf1 -all"] {
        assert!(is_spf_record(text), "{text:?}");
    }

    for text in ["", "v=spf2.0/pra", "v=spf10 -all", "v=spf1-all", "spf1 -all", " v=spf1 -all", "v=spf\u{e9}"] {
        assert!(!is_spf_record(text), "{text:?}");
        assert!(SpfRecord::parse(text, MAX_LENGTH).is_err(), "{text:?}");
    }
}

#[test]
fn syntax_errors_are_reported() {
    let terms = [
        "foo",
        "ip4",
        "ip4:1.2.3",
        "ip4:1.2.3.4/33",
        "ip4:1.2.3.4/+1",
        "ip4:1.2.3.4/ 24",
        "ip6:::g",
        "ip6:1.2.3.4",
        "a:",
        "a/33",
        "a//129",
        "a/24/64",
        "mx/",
        "ptr/24",
        "ptr:",
        "include",
        "include:",
        "include:nodot",
        "exists",
        "all:x",
        "all/24",
        "redirect=a.example redirect=b.example",
        "exp=a.example exp=b.example",
        "redirect=",
        "exp=%{c}.example.com",
        "foo=%",
        "foo=%{",
        "=bar",
        "-",
        "+",
        "1a",
    ];
    for terms in terms {
        let error = SpfRecord::parse(&format!("v=spf1 {terms}"), MAX_LENGTH).expect_err(terms);
        assert!(!error.to_string().is_empty(), "{terms:?}");
    }
}

#[test]
fn the_length_of_a_record_is_limited() {
    let text = format!("v=spf1{}", " ip4:10.0.0.1".repeat(50));
    assert!(SpfRecord::parse(&text, text.len()).is_ok());
    let error = SpfRecord::parse(&text, text.len() - 1).expect_err("one byte too long");
    assert!(error.to_string().contains("too long"));
}

#[test]
fn error_messages_stay_short_for_hostile_names() {
    let text = format!("v=spf1 {}", "x".repeat(3000));
    let error = SpfRecord::parse(&text, MAX_LENGTH).expect_err("an unknown mechanism");
    assert!(error.to_string().len() < 100);
}
