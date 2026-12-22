use std::sync::Arc;

use eggmail_dns::TlsaRecord;
use eggmail_testkit::{ManualClock, Random};
use eggmail_tls::dane::{presentation, verify, why_unusable};
use eggmail_tls::mta_sts::{MAX_AGE, MAX_MX_PATTERNS, MtaStsMode, MxPattern, parse_id, select_id};
use eggmail_tls::reporting::{
    FailedSession, MAX_ENDPOINTS, PolicyTotals, ReportEndpoint, ReportLimits, ReportedPolicy, TlsReportCollector,
    parse_endpoints, select_endpoints,
};
use eggmail_tls::{MtaStsPolicy, PolicyType, TlsFailure};

use crate::pki::{MX, NOW, parsed, self_signed};

const ROUNDS: usize = 4000;
const NOISE: &str = " \t\r\n:;,=*.-_@/\\\"'!0123456789abcxyz\u{FEFF}ü\0";
const POLICY: &str =
    "version: STSv1\r\nmode: enforce\r\nmx: mail.example.com\r\nmx: *.example.net\r\nmax_age: 604800\r\n";
const POLICY_RECORD: &str = "v=STSv1; id=20190429T010101";
const REPORT_RECORD: &str = "v=TLSRPTv1; rua=mailto:reports@example.com,https://reports.example.com/tlsrpt";

fn damaged(random: &mut Random, text: &str) -> String {
    let mut chars: Vec<char> = text.chars().collect();
    for _ in 0..random.in_range(1..6) {
        if chars.is_empty() {
            break;
        }

        let index = random.below(chars.len());
        let noise = random.text(NOISE, 1).remove(0);
        match random.below(4) {
            0 => {
                chars.remove(index);
            }
            1 => chars.insert(index, noise),
            2 => chars[index] = noise,
            _ => {
                let end = chars.len().min(index + random.in_range(1..20));
                let piece = chars[index..end].to_vec();
                let at = random.below(chars.len());
                chars.splice(at..at, piece);
            }
        }
    }

    chars.into_iter().collect()
}

fn inputs(seed: u64, valid: &'static str, alphabet: &'static str) -> impl Iterator<Item = String> {
    let mut random = Random::new(seed);
    let changed = (0..ROUNDS).map(move |round| match round % 3 {
        0 => {
            let length = random.below(200);
            random.text(alphabet, length)
        }
        1 => damaged(&mut random, valid),
        _ => {
            let once = damaged(&mut random, valid);
            damaged(&mut random, &once)
        }
    });
    std::iter::once(valid.to_owned()).chain(changed)
}

#[test]
fn every_accepted_policy_keeps_its_promises() {
    let alphabet = "version:STSv1modeforcetingnx\r\n *.-_a.example.commax_age0123456789";
    let mut accepted = 0;
    for input in inputs(1, POLICY, alphabet) {
        let Ok(policy) = MtaStsPolicy::parse(input.as_bytes()) else {
            continue;
        };
        accepted += 1;
        assert!(policy.max_age <= MAX_AGE);
        assert!(policy.mode == MtaStsMode::None || !policy.mx_patterns.is_empty());
        assert!(policy.mx_patterns.len() <= MAX_MX_PATTERNS);
        for pattern in &policy.mx_patterns {
            assert_eq!(MxPattern::parse(pattern.as_str()).as_ref(), Some(pattern));
        }

        assert_eq!(MtaStsPolicy::parse(policy.lines.join("\n").as_bytes()), Ok(policy));
    }

    assert!(accepted > 5, "{accepted} policies accepted");
}

#[test]
fn random_bytes_are_never_a_problem_for_the_policy_parser() {
    let mut random = Random::new(2);
    for _ in 0..ROUNDS {
        let length = random.below(300);
        let _ = MtaStsPolicy::parse(&random.bytes(length));
    }
}

#[test]
fn a_pattern_matches_itself_or_exactly_one_more_label() {
    let mut random = Random::new(3);
    for _ in 0..ROUNDS {
        let (pattern_length, host_length) = (random.below(30), random.below(40));
        let text = random.text("abc.-*_ ü\t01xn--", pattern_length);
        let host = random.text("abc.-*_ ü\t01xn--", host_length);
        let Some(pattern) = MxPattern::parse(&text) else {
            continue;
        };
        let _ = pattern.matches(&host);
        match pattern.as_str().strip_prefix("*.") {
            Some(parent) => {
                assert!(!pattern.matches(parent));
                assert!(pattern.matches(&format!("x.{parent}")));
                assert!(!pattern.matches(&format!("y.x.{parent}")));
            }
            None => assert!(pattern.matches(pattern.as_str())),
        }
    }
}

#[test]
fn accepted_ids_are_short_and_alphanumeric() {
    let ids: Vec<String> =
        inputs(4, POLICY_RECORD, "v=STSv1; id=abc0123-_ \t").filter_map(|record| parse_id(&record)).collect();

    assert!(ids.len() > 5, "{} ids accepted", ids.len());
    for id in ids {
        assert!((1..=32).contains(&id.len()) && id.bytes().all(|byte| byte.is_ascii_alphanumeric()), "{id}");
    }
}

#[test]
fn accepted_reporting_addresses_are_safe_to_use() {
    let alphabet = "v=TLSRPTv1;rua=mailto:@.example.com,https://abc/?!";
    let mut accepted = 0;
    for endpoints in inputs(5, REPORT_RECORD, alphabet).filter_map(|record| parse_endpoints(&record)) {
        accepted += 1;
        assert!((1..=MAX_ENDPOINTS).contains(&endpoints.len()));
        for endpoint in endpoints {
            match endpoint {
                ReportEndpoint::Https(url) => assert!(url.host().contains('.')),
                ReportEndpoint::Mailbox(address) => {
                    assert_eq!(address.matches('@').count(), 1, "{address}");
                    assert!(!address.contains(|c: char| c <= ' '), "{address}");
                }
            }
        }
    }

    assert!(accepted > 5, "{accepted} records accepted");
}

#[test]
fn choosing_among_mixed_records_never_panics() {
    let mut random = Random::new(6);
    let seeds = [POLICY_RECORD, REPORT_RECORD, "v=spf1 -all", "", "v=STSv1"];
    for _ in 0..500 {
        let records: Vec<String> = (0..random.below(5))
            .map(|_| {
                let seed = *random.pick(&seeds);
                damaged(&mut random, seed)
            })
            .collect();
        let _ = select_id(records.iter().map(String::as_str));
        let _ = select_endpoints(records.iter().map(String::as_str));
    }
}

fn random_record(random: &mut Random) -> TlsaRecord {
    let length = random.below(70);
    TlsaRecord {
        usage: random.byte() % 6,
        selector: random.byte() % 4,
        matching_type: random.byte() % 4,
        data: random.bytes(length),
    }
}

#[test]
fn a_usable_record_is_well_formed() {
    let mut random = Random::new(7);
    for _ in 0..ROUNDS {
        let record = random_record(&mut random);
        let _ = presentation("_25._tcp.mx.example.com", &record);
        if why_unusable(&record).is_none() {
            assert!((2..=3).contains(&record.usage) && record.selector <= 1);
            assert!(match record.matching_type {
                0 => !record.data.is_empty(),
                1 => record.data.len() == 32,
                2 => record.data.len() == 64,
                _ => false,
            });
        }
    }
}

#[test]
fn random_records_never_authenticate_a_certificate() {
    let mut random = Random::new(8);
    let chain = parsed(&[&self_signed(&[MX])]);
    for _ in 0..300 {
        let records: Vec<TlsaRecord> = (0..random.below(5)).map(|_| random_record(&mut random)).collect();

        assert!(verify(&records, &chain[0], &[], &[MX.to_owned()], NOW).result.is_err());
    }
}

#[test]
fn every_session_is_counted_or_dropped() {
    let mut random = Random::new(10);
    let limits = ReportLimits {
        domain_days: 50,
        policies_per_domain: 3,
        failure_details_per_policy: 10,
        ..ReportLimits::default()
    };
    let collector = TlsReportCollector::new(Arc::new(ManualClock::starting_at(NOW)), limits);
    for _ in 0..ROUNDS {
        let (domain_length, line_length) = (random.below(12), random.below(10));
        let domain = random.text("ab.c-", domain_length);
        let policy = ReportedPolicy {
            policy_type: *random.pick(&[PolicyType::NoPolicyFound, PolicyType::Sts, PolicyType::Tlsa]),
            lines: vec![random.text("ab", line_length)],
            mx_hosts: Vec::new(),
        };
        if random.chance(2) {
            collector.record_success(&domain, &policy);
        } else {
            let session = FailedSession {
                failure: *random.pick(&TlsFailure::ALL),
                mx_host: random.text("mx.ab", 6),
                sending_address: None,
                receiving_address: None,
                information: Some(random.any_text(400)),
            };
            collector.record_failure(&domain, &policy, session);
        }
    }

    let totals = collector.snapshot();
    let counted: u64 = totals.iter().flat_map(|totals| &totals.policies).map(PolicyTotals::sessions).sum();
    assert!(totals.len() <= 50);
    assert_eq!(counted + collector.dropped_session_count(), ROUNDS as u64);
}

#[test]
fn the_names_in_reports_are_the_ones_of_rfc_8460() {
    for failure in TlsFailure::ALL {
        let json = serde_json::to_string(&failure).expect("JSON");

        assert_eq!(json, format!("\"{failure}\""));
        assert_eq!(serde_json::from_str::<TlsFailure>(&json).expect("a failure"), failure);
    }

    assert_eq!(TlsFailure::CertificateHostMismatch.name(), "certificate-host-mismatch");
    let types = [PolicyType::Sts, PolicyType::Tlsa, PolicyType::NoPolicyFound];
    assert_eq!(serde_json::to_string(&types).expect("JSON"), r#"["sts","tlsa","no-policy-found"]"#);
}
