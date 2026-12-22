use std::io::Read as _;
use std::net::IpAddr;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use eggmail_core::HttpsUrl;
use eggmail_core::https::{HttpsError, HttpsMethod};
use eggmail_dns::{RecordType, TlsaRecord};
use eggmail_testkit::{ManualClock, ScriptedHttps, StaticDns, https_response};
use eggmail_tls::reporting::{
    DomainTotals, FailedSession, HttpsReportSender, MAX_ENDPOINTS, PolicyTotals, ReportEndpoint, ReportLimits,
    ReportSendError, ReportedPolicy, TlsReport, TlsReportCollector, TlsReporter, find_endpoints, parse_endpoint,
    parse_endpoints, select_endpoints,
};
use eggmail_tls::{MtaStsPolicy, PolicyType, TlsFailure};
use flate2::read::GzDecoder;
use serde_json::{Value, json};
use time::macros::{date, datetime};

const DOMAIN: &str = "company-y.example";

fn endpoints(record: &str) -> Vec<String> {
    parse_endpoints(record).expect(record).iter().map(ToString::to_string).collect()
}

fn enforced() -> ReportedPolicy {
    let text = "version: STSv1\nmode: enforce\nmx: *.mail.company-y.example\nmax_age: 86400\n";
    ReportedPolicy::mta_sts(&MtaStsPolicy::parse(text.as_bytes()).expect("a policy"))
}

fn pinned() -> ReportedPolicy {
    let record = TlsaRecord { usage: 3, selector: 1, matching_type: 1, data: vec![0; 32] };
    ReportedPolicy::tlsa("_25._tcp.mx1.company-y.example", &[record])
}

fn failed(failure: TlsFailure, mx_host: &str) -> FailedSession {
    FailedSession {
        failure,
        mx_host: mx_host.to_owned(),
        sending_address: None,
        receiving_address: None,
        information: None,
    }
}

fn collector_with(limits: ReportLimits) -> (Arc<ManualClock>, TlsReportCollector) {
    let clock = Arc::new(ManualClock::starting_at(datetime!(2026-10-11 8:00 UTC)));
    (Arc::clone(&clock), TlsReportCollector::new(clock, limits))
}

fn collector() -> TlsReportCollector {
    collector_with(ReportLimits::default()).1
}

fn only<T>(mut items: Vec<T>) -> T {
    assert_eq!(items.len(), 1);
    items.remove(0)
}

#[test]
fn a_record_lists_mailboxes_and_https_addresses() {
    assert_eq!(
        parse_endpoints("v=TLSRPTv1; rua=mailto:reports@example.com,https://reports.example.com/v1/tlsrpt"),
        Some(vec![
            ReportEndpoint::Mailbox("reports@example.com".to_owned()),
            ReportEndpoint::Https(HttpsUrl::parse("https://reports.example.com/v1/tlsrpt").expect("an address")),
        ])
    );
}

#[test]
fn spacing_case_unknown_tags_and_unsupported_addresses_are_tolerated() {
    let spaced = " v=TLSRPTv1 ;  RUA = mailto:a@example.com , mailto:B@Example.com ; ext=1; ";
    let mixed = "v=TLSRPTv1; rua=ftp://x.example.com/a,http://x.example.com/a,mailto:a@example.com?subject=x";

    assert_eq!(endpoints(spaced), ["mailto:a@example.com", "mailto:B@Example.com"]);
    assert_eq!(endpoints(mixed), ["mailto:a@example.com"]);
}

#[test]
fn records_without_a_usable_address_are_refused() {
    for record in [
        "",
        "v=TLSRPTv1",
        "v=TLSRPTv1;",
        "v=TLSRPTv1; rua=",
        "v=TLSRPTv1; rua=ftp://x.example.com",
        "v=TLSRPTv2; rua=mailto:a@example.com",
        "rua=mailto:a@example.com; v=TLSRPTv1",
        "v=TLSRPTv1; rua=mailto:a@example.com; rua=mailto:b@example.com",
        "v=TLSRPTv1; rua=mailto:not-an-address",
        "v=TLSRPTv1; rua=mailto:@example.com",
        "v=TLSRPTv1; rua=mailto:a@b@example.com",
        "v=TLSRPTv1; rua=mailto:a b@example.com",
        "v=TLSRPTv1; rua=mailto:a@bad host",
        "v=TLSRPTv1; rua=https://user:pw@reports.example.com/x",
        "v=TLSRPTv1; rua=https://localhost/x",
        "v=TLSRPTv1; rua=https://192.0.2.7/x",
        "v=TLSRPTv1; rua=https://[::1]/x",
        "v=TLSRPTv1; rua=https:///x",
        "v=TLSRPTv1; garbage",
    ] {
        assert_eq!(parse_endpoints(record), None, "{record}");
    }

    assert_eq!(parse_endpoints(&format!("v=TLSRPTv1; rua=mailto:a@example.com; x={}", "a".repeat(5000))), None);
}

#[test]
fn an_invalid_international_host_is_skipped() {
    let invalid = "https://reports.example\u{FFFD}epor.example.com/tlsrpt";

    assert_eq!(parse_endpoint(invalid), None);
    assert_eq!(
        endpoints(&format!("v=TLSRPTv1; rua={invalid},mailto:r@example.com")),
        ["mailto:r@example.com"]
    );
}

#[test]
fn the_number_of_addresses_is_limited() {
    let many: Vec<String> = (0..20).map(|number| format!("mailto:r{number}@example.com")).collect();

    assert_eq!(endpoints(&format!("v=TLSRPTv1; rua={}", many.join(","))).len(), MAX_ENDPOINTS);
}

#[test]
fn a_domain_has_exactly_one_reporting_record() {
    let valid = "v=TLSRPTv1; rua=mailto:a@example.com";

    assert!(select_endpoints(["unrelated", valid]).is_some());
    assert_eq!(select_endpoints([valid, "v=TLSRPTv1; rua=mailto:b@example.com"]), None);
    assert_eq!(select_endpoints(["v=TLSRPTv1; rua=junk"]), None);
    assert_eq!(select_endpoints([]), None);
}

#[tokio::test]
async fn addresses_are_looked_up_below_the_domain() {
    let dns = StaticDns::default();
    dns.txt("_smtp._tls.example.com", "v=TLSRPTv1; rua=mailto:a@example.com");
    dns.fail("_smtp._tls.broken.example", RecordType::TXT);

    assert!(find_endpoints(&dns, "Example.com.").await.is_some());
    for domain in ["other.example", "bad domain", "broken.example"] {
        assert_eq!(find_endpoints(&dns, domain).await, None);
    }
}

#[test]
fn sessions_are_counted_per_policy() {
    let collector = collector();
    let expired = FailedSession {
        sending_address: Some(IpAddr::from([192, 0, 2, 1])),
        receiving_address: Some(IpAddr::from([198, 51, 100, 5])),
        ..failed(TlsFailure::CertificateExpired, "mail.example.com")
    };
    for _ in 0..5 {
        collector.record_success("EXAMPLE.com.", &enforced());
    }

    collector.record_failure("example.com", &enforced(), failed(TlsFailure::StarttlsNotSupported, "mail.example.com"));
    collector.record_failure("example.com", &enforced(), expired.clone());
    collector.record_failure("example.com", &enforced(), expired.clone());
    collector.record_success("example.com", &ReportedPolicy::none());
    collector.record_success("not a domain", &enforced());

    let totals = only(collector.snapshot());
    assert_eq!((totals.domain.as_str(), totals.day), ("example.com", date!(2026 - 10 - 11)));
    let [sts, none] = totals.policies.as_slice() else {
        panic!("{} policies", totals.policies.len());
    };
    assert_eq!((sts.successes, sts.failures, sts.failure_details.len()), (5, 3, 2));
    assert_eq!((sts.failure_details[0].sessions, &sts.failure_details[0].session), (2, &expired));
    assert_eq!((none.policy.policy_type, none.successes), (PolicyType::NoPolicyFound, 1));
    assert_eq!(collector.dropped_session_count(), 1);
}

#[test]
fn only_completed_days_are_drained() {
    let (clock, collector) = collector_with(ReportLimits::default());
    clock.set_wall_clock(datetime!(2026-10-11 23:59 UTC));
    collector.record_success("example.com", &enforced());
    clock.advance(Duration::from_secs(120));
    collector.record_success("example.com", &enforced());
    collector.record_success("example.com", &enforced());
    assert_eq!(collector.snapshot().len(), 2);

    let completed = only(collector.drain_completed_days());

    assert_eq!((completed.day, completed.policies[0].successes), (date!(2026 - 10 - 11), 1));
    assert!(collector.drain_completed_days().is_empty());
    assert_eq!(only(collector.drain_all()).policies[0].successes, 2);
    assert!(collector.snapshot().is_empty());
}

#[test]
fn limits_hold_the_memory_and_every_session_stays_counted() {
    let limits =
        ReportLimits { domain_days: 2, policies_per_domain: 2, failure_details_per_policy: 3, text_length: 10 };
    let (_, collector) = collector_with(limits);
    for number in 0..10 {
        let session = FailedSession {
            information: Some("đ".repeat(100)),
            ..failed(TlsFailure::ValidationFailure, &format!("mx{number}.example.com"))
        };
        collector.record_failure("example.com", &enforced(), session);
    }

    let totals = only(only(collector.snapshot()).policies);
    assert_eq!((totals.failures, totals.failure_details.len(), totals.failures_without_detail), (10, 3, 7));
    assert_eq!(totals.failure_details[0].session.information.as_deref(), Some("đđđđđ"));
    assert_eq!(totals.failure_details[0].session.mx_host, "mx0.exampl");

    collector.record_success("example.com", &ReportedPolicy::none());
    collector.record_success("example.com", &pinned());
    collector.record_success("a.example", &enforced());
    collector.record_success("b.example", &enforced());
    assert_eq!(collector.dropped_session_count(), 2);
}

#[test]
fn threads_count_together() {
    let collector = collector();
    let policy = enforced();
    thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for number in 0..1000 {
                    let session = failed(TlsFailure::CertificateHostMismatch, &format!("mx{}", number % 7));
                    collector.record_success("example.com", &policy);
                    collector.record_failure("example.com", &policy, session);
                }
            });
        }
    });

    let totals = only(only(collector.snapshot()).policies);
    assert_eq!((totals.successes, totals.failures), (8000, 8000));
    assert_eq!(totals.failure_details.iter().map(|detail| detail.sessions).sum::<u64>(), 8000);
}

#[test]
fn stored_totals_are_added_again_without_a_loss() {
    let collector = collector();
    collector.record_success("example.com", &enforced());
    collector.record_failure("example.com", &enforced(), failed(TlsFailure::CertificateExpired, "mx.example.com"));
    let first = only(collector.drain_all());
    let stored = serde_json::to_string(&first.policies).expect("JSON");
    let read: Vec<PolicyTotals> = serde_json::from_str(&stored).expect("the stored totals");
    assert_eq!(read, first.policies);

    collector.absorb(first.clone());
    collector.absorb(DomainTotals { policies: read.clone(), ..first.clone() });
    let absorbed = only(collector.snapshot());
    let mut merged = first;
    merged.absorb(read, &ReportLimits::default());

    assert_eq!(absorbed, merged);
    assert_eq!((merged.policies[0].successes, merged.policies[0].failures), (2, 2));
    assert_eq!(merged.policies[0].failure_details[0].sessions, 2);
}

fn reporter() -> TlsReporter {
    TlsReporter {
        organization: "Org \"Quoted\" \\ <x>".to_owned(),
        contact: "tls-reports@sender.example".to_owned(),
        submitter: "sender.example".to_owned(),
    }
}

fn sample() -> DomainTotals {
    let collector = collector();
    for _ in 0..53 {
        collector.record_success(DOMAIN, &enforced());
    }

    for _ in 0..10 {
        let session = FailedSession {
            sending_address: Some("2001:db8:abcd:12::1".parse().expect("an address")),
            receiving_address: Some(IpAddr::from([203, 0, 113, 5])),
            ..failed(TlsFailure::CertificateExpired, "mx1.mail.company-y.example")
        };
        collector.record_failure(DOMAIN, &enforced(), session);
    }

    let without_starttls = FailedSession {
        information: Some("454 TLS not available".to_owned()),
        ..failed(TlsFailure::StarttlsNotSupported, "mx2.mail.company-y.example")
    };
    collector.record_failure(DOMAIN, &enforced(), without_starttls);
    collector.record_success(DOMAIN, &pinned());
    collector.record_success(DOMAIN, &ReportedPolicy::none());
    only(collector.snapshot())
}

fn json_of(report: &TlsReport) -> Value {
    let mut json = String::new();
    GzDecoder::new(report.compressed.as_slice()).read_to_string(&mut json).expect("a gzip stream");
    serde_json::from_str(&json).expect("JSON")
}

#[test]
fn a_report_has_the_structure_of_rfc_8460() {
    let report = reporter().report(&sample(), "report-123").expect("a report");

    assert_eq!(
        json_of(&report),
        json!({
            "organization-name": "Org \"Quoted\" \\ <x>",
            "date-range": { "start-datetime": "2026-10-11T00:00:00Z", "end-datetime": "2026-10-11T23:59:59Z" },
            "contact-info": "tls-reports@sender.example",
            "report-id": "report-123",
            "policies": [
                {
                    "policy": {
                        "policy-type": "sts",
                        "policy-string":
                            ["version: STSv1", "mode: enforce", "mx: *.mail.company-y.example", "max_age: 86400"],
                        "policy-domain": "company-y.example",
                        "mx-host": ["*.mail.company-y.example"]
                    },
                    "summary": { "total-successful-session-count": 53, "total-failure-session-count": 11 },
                    "failure-details": [
                        {
                            "result-type": "certificate-expired",
                            "sending-mta-ip": "2001:db8:abcd:12::1",
                            "receiving-mx-hostname": "mx1.mail.company-y.example",
                            "receiving-ip": "203.0.113.5",
                            "failed-session-count": 10
                        },
                        {
                            "result-type": "starttls-not-supported",
                            "receiving-mx-hostname": "mx2.mail.company-y.example",
                            "failed-session-count": 1,
                            "additional-information": "454 TLS not available"
                        }
                    ]
                },
                {
                    "policy": {
                        "policy-type": "tlsa",
                        "policy-string":
                            [format!("_25._tcp.mx1.company-y.example. IN TLSA ( 3 1 1 {} )", "00".repeat(32))],
                        "policy-domain": "company-y.example"
                    },
                    "summary": { "total-successful-session-count": 1, "total-failure-session-count": 0 }
                },
                {
                    "policy": { "policy-type": "no-policy-found", "policy-domain": "company-y.example" },
                    "summary": { "total-successful-session-count": 1, "total-failure-session-count": 0 }
                }
            ]
        })
    );
}

#[test]
fn the_file_name_follows_rfc_8460_and_its_parts_cannot_add_separators() {
    let begin = datetime!(2026-10-11 0:00 UTC).unix_timestamp();
    let end = begin + 86_399;
    let hostile = TlsReporter { submitter: "se!nder/..\\x".to_owned(), ..reporter() };

    let named = reporter().report(&sample(), "report-123").expect("a report").file_name;
    let cleaned = hostile.report(&sample(), "a!b").expect("a report").file_name;

    assert_eq!(named, format!("sender.example!company-y.example!{begin}!{end}!report-123.json.gz"));
    assert_eq!(cleaned, format!("se_nder_.._x!company-y.example!{begin}!{end}!a_b.json.gz"));
}

fn receiver() -> HttpsUrl {
    HttpsUrl::parse("https://reports.example.com/tlsrpt").expect("an address")
}

#[tokio::test]
async fn a_report_is_posted_compressed() {
    let https = ScriptedHttps::answering(|_| Ok(https_response(200, "", "")));
    let sender = HttpsReportSender::new(Arc::clone(&https) as _);

    assert_eq!(sender.send(&receiver(), b"compressed report").await, Ok(()));

    let request = only(https.requests());
    assert_eq!((request.method, request.url.as_str()), (HttpsMethod::Post, "https://reports.example.com/tlsrpt"));
    assert_eq!(request.header("Content-Type"), Some("application/tlsrpt+gzip"));
    assert_eq!(request.header("User-Agent"), Some("EggMail-TLS-RPT/1.0"));
    assert_eq!(request.body, b"compressed report");
}

#[tokio::test]
async fn only_success_statuses_count_as_sent() {
    for (status, expected) in [
        (202, Ok(())),
        (204, Ok(())),
        (302, Err(ReportSendError::Redirected(302))),
        (400, Err(ReportSendError::Refused(400))),
        (500, Err(ReportSendError::Refused(500))),
    ] {
        let sender = HttpsReportSender::new(ScriptedHttps::answering(move |_| Ok(https_response(status, "", ""))));

        assert_eq!(sender.send(&receiver(), b"report").await, expected);
    }
}

#[tokio::test(start_paused = true)]
async fn failed_and_endless_requests_are_reported() {
    let https = ScriptedHttps::answering(|_| Err(HttpsError::Connection));
    let sender = HttpsReportSender::new(Arc::clone(&https) as _).with_timeout(Duration::from_secs(3));

    let refused = sender.send(&receiver(), b"report").await;
    https.never_answer();
    let endless = sender.send(&receiver(), b"report").await;

    assert_eq!(refused, Err(ReportSendError::Https(HttpsError::Connection)));
    assert_eq!(endless, Err(ReportSendError::TimedOut));
}

#[tokio::test]
async fn an_oversized_report_is_never_sent() {
    let https = ScriptedHttps::answering(|_| Ok(https_response(200, "", "")));
    let sender = HttpsReportSender::new(Arc::clone(&https) as _);

    let sent = sender.send(&receiver(), &vec![0; 10 * 1024 * 1024 + 1]).await;

    assert_eq!(sent, Err(ReportSendError::ReportTooLarge));
    assert_eq!(https.request_count(), 0);
}
