use eggmail_auth::dmarc::AlignmentMode::{Relaxed, Strict};
use eggmail_auth::dmarc::InvalidDmarcRecord::{
    InvalidPolicy, InvalidSubdomainPolicy, MissingVersion, TooLong, TooManyTags,
};
use eggmail_auth::dmarc::record::{MAX_RECORD_LENGTH, MAX_REPORT_URIS};
use eggmail_auth::dmarc::{DmarcPolicy, DmarcRecord, ReportUri, is_dmarc_record};

fn parse(text: &str) -> DmarcRecord {
    DmarcRecord::parse(text).unwrap_or_else(|error| panic!("{text:?}: {error}"))
}

fn parse_with(tag: &str) -> DmarcRecord {
    parse(&format!("v=DMARC1; p=reject; {tag}"))
}

fn addresses(uris: &[ReportUri]) -> Vec<&str> {
    uris.iter().filter_map(|uri| uri.mail_address.as_ref()).map(|address| address.as_str()).collect()
}

#[test]
fn every_tag_is_read() {
    let text = "v=DMARC1; p=reject; sp=quarantine; adkim=s; aspf=s; pct=25; rua=mailto:agg@example.com; \
                ruf=mailto:fail@example.com; fo=1:d; rf=afrf; ri=3600";
    let record = parse(text);
    assert_eq!(record.text, text);
    assert_eq!(record.policy, DmarcPolicy::Reject);
    assert_eq!(record.subdomain_policy, Some(DmarcPolicy::Quarantine));
    assert_eq!((record.dkim_alignment, record.spf_alignment), (Strict, Strict));
    assert_eq!(record.percentage, 25);
    assert_eq!(addresses(&record.aggregate_report_uris), ["agg@example.com"]);
    assert_eq!(addresses(&record.failure_report_uris), ["fail@example.com"]);
    assert_eq!((record.failure_options.as_str(), record.failure_report_format.as_str()), ("1:d", "afrf"));
    assert_eq!(record.report_interval_seconds, 3600);
    assert!(!record.is_monitoring_fallback);
}

#[test]
fn missing_tags_have_defaults() {
    let record = parse("v=DMARC1; p=none");
    assert_eq!((record.policy, record.subdomain_policy), (DmarcPolicy::None, None));
    assert_eq!((record.dkim_alignment, record.spf_alignment), (Relaxed, Relaxed));
    assert_eq!(record.percentage, 100);
    assert!(record.aggregate_report_uris.is_empty() && record.failure_report_uris.is_empty());
    assert_eq!((record.failure_options.as_str(), record.failure_report_format.as_str()), ("0", "afrf"));
    assert_eq!(record.report_interval_seconds, 86_400);
}

#[test]
fn whitespace_case_order_and_unknown_tags_do_not_matter() {
    let records = [
        "v=DMARC1;p=reject",
        "v=DMARC1; p=reject;",
        "v=DMARC1;;; p=reject ;;",
        "  v = DMARC1 ;  p = reject  ",
        "v=DMARC1 ; p=reject",
        "\tv=DMARC1;\tp=reject",
        "V=dmarc1; P=REJECT",
        "v=DMARC1; foo; p=reject",
        "v=DMARC1; unknown=tag; p=reject; x-ext=1",
        "v=DMARC1; rua=mailto:a@example.com; p=reject",
    ];
    for text in records {
        assert_eq!(parse(text).policy, DmarcPolicy::Reject, "{text:?}");
    }
}

#[test]
fn a_repeated_tag_keeps_its_first_value() {
    let record = parse("v=DMARC1; p=quarantine; p=reject; pct=10; pct=90; adkim=s; adkim=r");
    assert_eq!((record.policy, record.percentage), (DmarcPolicy::Quarantine, 10));
    assert_eq!(record.dkim_alignment, Strict);
}

#[test]
fn a_record_starts_with_its_version() {
    let others = ["v=DMARC10; p=none", "v=DMARC2; p=none", "p=none; v=DMARC1", "v=spf1 -all", "", "DMARC1; p=none"];
    for text in others {
        assert!(!is_dmarc_record(text), "{text:?}");
        assert_eq!(DmarcRecord::parse(text), Err(MissingVersion), "{text:?}");
    }
}

#[test]
fn a_missing_or_invalid_policy_without_a_report_address_is_an_error() {
    let cases = [
        ("v=DMARC1", InvalidPolicy),
        ("v=DMARC1; sp=reject", InvalidPolicy),
        ("v=DMARC1; p=banana", InvalidPolicy),
        ("v=DMARC1; p=", InvalidPolicy),
        ("v=DMARC1; pct=50", InvalidPolicy),
        ("v=DMARC1; p=reject; sp=banana", InvalidSubdomainPolicy),
        ("v=DMARC1; rua=not a uri,,mailto:", InvalidPolicy),
    ];
    for (text, error) in cases {
        assert_eq!(DmarcRecord::parse(text), Err(error), "{text:?}");
    }
}

#[test]
fn a_missing_or_invalid_policy_with_a_report_address_means_monitoring() {
    for tags in ["", "p=banana; ", "p=reject; sp=banana; "] {
        let record = parse(&format!("v=DMARC1; {tags}rua=mailto:a@example.com"));
        assert_eq!((record.policy, record.subdomain_policy), (DmarcPolicy::None, None), "{tags:?}");
        assert!(record.is_monitoring_fallback, "{tags:?}");
    }
}

#[test]
fn an_invalid_percentage_counts_as_100() {
    let cases = [
        ("pct=0", 0),
        ("pct=1", 1),
        ("pct=100", 100),
        ("pct = 50", 50),
        ("pct=101", 100),
        ("pct=-5", 100),
        ("pct=+5", 100),
        ("pct=50%", 100),
        ("pct=abc", 100),
        ("pct=", 100),
        ("pct=99999", 100),
    ];
    for (tag, expected) in cases {
        assert_eq!(parse_with(tag).percentage, expected, "{tag}");
    }
}

#[test]
fn anything_but_strict_alignment_is_relaxed() {
    for (value, expected) in
        [("r", Relaxed), ("s", Strict), ("S", Strict), ("x", Relaxed), ("", Relaxed), ("strict", Relaxed)]
    {
        assert_eq!(parse_with(&format!("adkim={value}")).dkim_alignment, expected, "{value:?}");
        assert_eq!(parse_with(&format!("aspf={value}")).spf_alignment, expected, "{value:?}");
    }
}

#[test]
fn unknown_failure_options_are_dropped() {
    let cases = [
        ("fo=0", "0"),
        ("fo=1", "1"),
        ("fo=0:1:d:s", "0:1:d:s"),
        ("fo=d:s", "d:s"),
        ("fo=x", "0"),
        ("fo=1:x:s:1", "1:s"),
        ("fo=", "0"),
    ];
    for (tag, expected) in cases {
        assert_eq!(parse_with(tag).failure_options, expected, "{tag}");
    }
}

#[test]
fn an_invalid_report_interval_counts_as_a_day() {
    let cases = [
        ("ri=3600", 3600),
        ("ri=0", 86_400),
        ("ri=-1", 86_400),
        ("ri=abc", 86_400),
        ("ri=99999999999", 99_999_999_999),
    ];
    for (tag, expected) in cases {
        assert_eq!(parse_with(tag).report_interval_seconds, expected, "{tag}");
    }
}

#[test]
fn a_list_of_report_addresses_keeps_the_usable_ones() {
    let record = parse(
        "v=DMARC1; p=none; rua=mailto:a@example.com!10m, mailto:b@example.net!500k ,garbage, \
         https://example.org/r, mailto:bad@@x, mailto:c@example.org",
    );
    let uris = &record.aggregate_report_uris;
    assert_eq!(addresses(uris), ["a@example.com", "b@example.net", "c@example.org"]);
    let sizes: Vec<Option<u64>> = uris.iter().map(|uri| uri.max_size).collect();
    assert_eq!(sizes, [Some(10 * 1024 * 1024), Some(500 * 1024), None, None]);
    assert_eq!((uris[2].uri.as_str(), uris[2].is_mailbox()), ("https://example.org/r", false));
}

#[test]
fn hostile_records_are_bounded() {
    let long = format!("v=DMARC1; p=none; rua=mailto:a@example.com; x={}", "a".repeat(MAX_RECORD_LENGTH));
    assert_eq!(DmarcRecord::parse(&long), Err(TooLong));

    let tags: String = (0..100).map(|i| format!("; x{i}=1")).collect();
    assert_eq!(DmarcRecord::parse(&format!("v=DMARC1; p=none{tags}")), Err(TooManyTags));

    let uris: Vec<String> = (0..100).map(|i| format!("mailto:u{i}@example.com")).collect();
    let record = parse(&format!("v=DMARC1; p=none; rua={}", uris.join(",")));
    assert_eq!(record.aggregate_report_uris.len(), MAX_REPORT_URIS);
}
