use std::time::Duration;

use eggmail_tls::MtaStsPolicy;
use eggmail_tls::mta_sts::{
    MAX_AGE, MAX_MX_PATTERNS, MAX_POLICY_BYTES, MtaStsMode, MxPattern, parse_id, select_id,
};

const GOOD: &str =
    "version: STSv1\r\nmode: enforce\r\nmx: mail.example.com\r\nmx: *.example.net\r\nmax_age: 604800\r\n";

fn parse(text: &str) -> MtaStsPolicy {
    MtaStsPolicy::parse(text.as_bytes()).unwrap_or_else(|error| panic!("{text:?}: {error}"))
}

fn problem_of(text: &str) -> String {
    MtaStsPolicy::parse(text.as_bytes()).expect_err(text).to_string()
}

fn patterns(policy: &MtaStsPolicy) -> Vec<&str> {
    policy.mx_patterns.iter().map(MxPattern::as_str).collect()
}

#[test]
fn a_record_gives_the_policy_id() {
    for (record, id) in [
        ("v=STSv1; id=20190429T010101", "20190429T010101"),
        ("v=STSv1;id=abc", "abc"),
        ("  v=STSv1 ;  id = abc123 ; ", "abc123"),
        ("v=STSv1; id=abc; future=ignored", "abc"),
        ("v=STSv1; id=0123456789012345678901234567890a", "0123456789012345678901234567890a"),
    ] {
        assert_eq!(parse_id(record).as_deref(), Some(id), "{record}");
    }
}

#[test]
fn invalid_records_have_no_id() {
    for record in [
        "",
        "v=STSv1",
        "v=STSv1;",
        "v=STSv2; id=abc",
        "id=abc; v=STSv1",
        "v=STSv1; id=",
        "v=STSv1; id=has space",
        "v=STSv1; id=with-dash",
        "v=STSv1; id=01234567890123456789012345678901a",
        "v=STSv1; id=abc; id=def",
        "v=STSv1; garbage",
        "=STSv1; id=abc",
    ] {
        assert_eq!(parse_id(record), None, "{record}");
    }

    assert_eq!(parse_id(&format!("v=STSv1; id=abc; x={}", "a".repeat(2000))), None);
}

#[test]
fn a_domain_has_exactly_one_record() {
    assert_eq!(select_id(["something else", "v=STSv1; id=x1"]).as_deref(), Some("x1"));
    assert_eq!(select_id(["v=STSv1; id=a", "v=STSv1; id=b"]), None);
    assert_eq!(select_id(["v=STSv1; id=bad id"]), None);
    assert_eq!(select_id([]), None);
}

#[test]
fn a_policy_is_read_with_its_lines() {
    let policy = parse(GOOD);

    assert_eq!(policy.mode, MtaStsMode::Enforce);
    assert_eq!(patterns(&policy), ["mail.example.com", "*.example.net"]);
    assert_eq!(policy.max_age, Duration::from_secs(604_800));
    assert_eq!(
        policy.lines,
        ["version: STSv1", "mode: enforce", "mx: mail.example.com", "mx: *.example.net", "max_age: 604800"]
    );
}

#[test]
fn line_endings_case_spacing_blank_lines_unknown_keys_and_a_byte_order_mark_are_tolerated() {
    let mixed_endings = parse("version: STSv1\nmode: testing\r\nmx: a.example.com\nmax_age: 86400");
    let untidy = parse(
        "\u{FEFF}Version:STSv1\n\n  MODE :   Enforce  \nmx:\tMail.Example.COM.\nfuture_key: whatever\nmax_age:  60\n\n",
    );

    assert_eq!(mixed_endings.mode, MtaStsMode::Testing);
    assert_eq!(untidy.mode, MtaStsMode::Enforce);
    assert_eq!(patterns(&untidy), ["mail.example.com"]);
}

#[test]
fn mode_none_needs_no_mx() {
    let policy = parse("version: STSv1\nmode: none\nmax_age: 0\n");

    assert_eq!((policy.mode, policy.max_age), (MtaStsMode::None, Duration::ZERO));
    assert!(policy.mx_patterns.is_empty());
}

#[test]
fn the_maximum_age_is_limited_to_a_year() {
    let year = MAX_AGE.as_secs();
    for (text, seconds) in [
        ("31557600", year),
        ("31557601", year),
        ("99999999999", year),
        ("99999999999999999999", year),
        ("0", 0),
        ("0000000000042", 42),
    ] {
        let policy = parse(&format!("version: STSv1\nmode: testing\nmx: a.example.com\nmax_age: {text}\n"));

        assert_eq!(policy.max_age.as_secs(), seconds, "{text}");
    }
}

#[test]
fn invalid_policies_are_refused() {
    let without_age = "version: STSv1\nmode: enforce\nmx: a.example.com\n";
    for text in [
        String::new(),
        without_age.to_owned(),
        "mode: enforce\nmx: a.example.com\nmax_age: 1\n".to_owned(),
        "version: STSv1\nmx: a.example.com\nmax_age: 1\n".to_owned(),
        "version: STSv1\nmode: enforce\nmax_age: 1\n".to_owned(),
        "version: STSv1\nmode: testing\nmax_age: 1\n".to_owned(),
        "version: STSv2\nmode: enforce\nmx: a.example.com\nmax_age: 1\n".to_owned(),
        "version: STSv1\nversion: STSv1\nmode: none\nmax_age: 1\n".to_owned(),
        "version: STSv1\nmode: strict\nmx: a.example.com\nmax_age: 1\n".to_owned(),
        format!("{without_age}mode: testing\nmax_age: 1\n"),
        format!("{without_age}max_age: 1\nmax_age: 2\n"),
        format!("{without_age}max_age: -1\n"),
        format!("{without_age}max_age: 1.5\n"),
        format!("{without_age}max_age: \n"),
        format!("{without_age}max_age: 1\njunk without colon\n"),
        format!("{without_age}max_age: 1\nmx: not a host\n"),
        format!("{without_age}max_age: 1\nmx: *.*.example.com\n"),
        format!("{without_age}max_age: 1\nmx: mail.*.example.com\n"),
        format!("{without_age}max_age: 1\nmx: *\n"),
        format!("{without_age}max_age: 1\nmx: 192.0.2.1\n"),
        ":value\nversion: STSv1\n".to_owned(),
    ] {
        assert!(!problem_of(&text).is_empty());
    }
}

#[test]
fn the_number_of_mx_lines_and_the_size_are_limited() {
    let listing = |count: usize| {
        let mx: String = (0..count).map(|number| format!("mx: m{number}.example.com\n")).collect();
        format!("version: STSv1\nmode: enforce\nmax_age: 100\n{mx}")
    };

    assert_eq!(parse(&listing(MAX_MX_PATTERNS)).mx_patterns.len(), MAX_MX_PATTERNS);
    assert_eq!(problem_of(&listing(MAX_MX_PATTERNS + 1)), "too many mx lines");
    assert_eq!(problem_of(&format!("{GOOD}x: {}", "x".repeat(MAX_POLICY_BYTES))), "policy too large");
}

#[test]
fn a_policy_that_is_not_utf8_is_refused() {
    let problem = MtaStsPolicy::parse(&[0xFF, 0xFE, 0xFD]).expect_err("not UTF-8");

    assert!(problem.to_string().contains("UTF-8"));
}

#[test]
fn international_mx_names_become_ascii() {
    let policy = parse("version: STSv1\nmode: enforce\nmx: münchen.example.com\nmax_age: 1\n");

    assert_eq!(patterns(&policy), ["xn--mnchen-3ya.example.com"]);
}

#[test]
fn a_pattern_matches_hosts_the_way_rfc_8461_says() {
    for (pattern, host, expected) in [
        ("mail.example.com", "mail.example.com", true),
        ("mail.example.com", "MAIL.Example.COM", true),
        ("mail.example.com", "mail.example.com.", true),
        ("mail.example.com", "mail2.example.com", false),
        ("mail.example.com", "xmail.example.com", false),
        ("mail.example.com", "mail.example.com.evil.net", false),
        ("*.example.com", "mail.example.com", true),
        ("*.example.com", "MX1.EXAMPLE.COM.", true),
        ("*.example.com", "example.com", false),
        ("*.example.com", "a.b.example.com", false),
        ("*.example.com", "mail.example.com.evil.net", false),
        ("*.example.com", "badexample.com", false),
        ("*.example.com", ".example.com", false),
        ("*.example.com", "", false),
        ("*.example.com", "mail.example.org", false),
        ("mail.example.com", "not a host", false),
        ("mail.example.com", "192.0.2.1", false),
    ] {
        let matches = MxPattern::parse(pattern).expect(pattern).matches(host);

        assert_eq!(matches, expected, "{pattern} and {host}");
    }
}

#[test]
fn a_policy_allows_the_hosts_of_all_its_patterns() {
    let policy = parse(GOOD);
    let without_policy = parse("version: STSv1\nmode: none\nmax_age: 1\n");

    assert!(policy.allows("mail.example.com"));
    assert!(policy.allows("mx1.example.net"));
    assert!(!policy.allows("other.example.com"));
    assert!(!policy.allows("example.net"));
    assert!(without_policy.allows("anything.example.org"));
}
