use std::sync::Arc;

use eggmail_core::BoxFuture;
use eggmail_dns::{DnsError, DnsFailure, DnsRecord, DnsResolver, DnsResponse, RecordData, RecordType, ResponseCode};
use eggmail_testkit::StaticDns;
use eggmail_tls::dane::TlsaRecords;
use eggmail_tls::{DaneLookup, DaneLookups, TlsFailure};

use crate::pki::MX;

const TLSA_NAME: &str = "_25._tcp.mx.example.com";
const NEXT_HOP: &str = "example.com";
const TARGET: &str = "real.example.net";
const ANY_HASH: [u8; 32] = [0; 32];

fn authenticated_dns() -> StaticDns {
    let dns = StaticDns::default();
    dns.set_authenticated(true);
    dns
}

async fn find(dns: StaticDns, host: &str) -> DaneLookup {
    DaneLookups::new(Arc::new(dns)).find(host, 25, true, &[NEXT_HOP]).await
}

fn usable(lookup: DaneLookup) -> TlsaRecords {
    match lookup {
        DaneLookup::Usable(records) => records,
        other => panic!("not usable: {other:?}"),
    }
}

fn why_not_applicable(lookup: DaneLookup) -> String {
    match lookup {
        DaneLookup::NotApplicable(reason) => reason,
        other => panic!("applicable: {other:?}"),
    }
}

struct Answering(fn(&str, RecordType) -> Result<DnsResponse, DnsError>);

impl DnsResolver for Answering {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        Box::pin(async move { (self.0)(name, record_type) })
    }
}

#[tokio::test]
async fn authenticated_records_at_the_port_and_host_are_usable() {
    let dns = authenticated_dns();
    dns.tlsa(MX, 25, [3, 1, 1], &ANY_HASH);

    let records = usable(find(dns, "MX.Example.com.").await);

    assert_eq!(records.name, TLSA_NAME);
    assert_eq!(records.usable.len(), 1);
    assert!(records.ignored.is_empty());
    assert_eq!(records.reference_names, [MX, NEXT_HOP]);
}

#[tokio::test]
async fn the_port_is_part_of_the_name() {
    let dns = authenticated_dns();
    dns.tlsa(MX, 587, [3, 1, 1], &ANY_HASH);

    let found = DaneLookups::new(Arc::new(dns)).find(MX, 587, true, &[]).await;

    assert_eq!(usable(found).name, "_587._tcp.mx.example.com");
}

#[tokio::test]
async fn records_without_dnssec_are_ignored() {
    let dns = StaticDns::default();
    dns.tlsa(MX, 25, [3, 1, 1], &ANY_HASH);

    assert!(why_not_applicable(find(dns, MX).await).contains("not DNSSEC-authenticated"));
}

#[tokio::test]
async fn a_host_without_records_needs_no_dane() {
    let without_the_type = authenticated_dns();
    without_the_type.txt(TLSA_NAME, "another record at the same name");

    assert!(why_not_applicable(find(authenticated_dns(), MX).await).contains("TLSA records for mx.example.com"));
    assert!(why_not_applicable(find(without_the_type, MX).await).contains("TLSA records for mx.example.com"));
}

#[tokio::test]
async fn nothing_is_asked_about_a_host_in_a_zone_without_dnssec() {
    let dns = Arc::new(StaticDns::default());
    dns.address(MX, "192.0.2.1").fail(TLSA_NAME, RecordType::TLSA);

    let found = DaneLookups::new(Arc::clone(&dns) as Arc<dyn DnsResolver>).find(MX, 25, true, &[]).await;

    assert!(why_not_applicable(found).contains("addresses of mx.example.com are not DNSSEC-authenticated"));
    assert_eq!(dns.query_count_of(TLSA_NAME, RecordType::TLSA), 0);
}

#[tokio::test]
async fn a_failed_lookup_is_never_read_as_an_absent_record() {
    for (code, expected) in [
        (ResponseCode::SERVER_FAILURE, TlsFailure::DnssecInvalid),
        (ResponseCode::REFUSED, TlsFailure::ValidationFailure),
    ] {
        let dns = authenticated_dns();
        dns.fail_with(TLSA_NAME, RecordType::TLSA, code);

        let found = find(dns, MX).await;

        assert!(matches!(found, DaneLookup::Failed { failure, .. } if failure == expected), "{code}: {found:?}");
    }
}

#[tokio::test]
async fn a_lookup_without_an_answer_is_a_failure() {
    let dns = Answering(|_, _| Err(DnsError::new(DnsFailure::Network, "simulated transport failure")));

    let found = DaneLookups::new(Arc::new(dns)).find(MX, 25, true, &[]).await;

    assert!(matches!(found, DaneLookup::Failed { failure: TlsFailure::ValidationFailure, .. }), "{found:?}");
}

#[tokio::test]
async fn authenticated_records_that_are_all_unusable_are_reported_as_such() {
    let dns = authenticated_dns();
    for usage in [0, 1, 9] {
        dns.tlsa(MX, 25, [usage, 1, 1], &ANY_HASH);
    }

    let DaneLookup::Unusable(records) = find(dns, MX).await else {
        panic!("the records count as usable");
    };

    assert_eq!(records.ignored.len(), 3);
    assert!(records.usable.is_empty());
}

#[tokio::test]
async fn usable_records_work_next_to_ignored_ones() {
    let dns = authenticated_dns();
    dns.tlsa(MX, 25, [1, 1, 1], &ANY_HASH).tlsa(MX, 25, [3, 1, 1], &ANY_HASH).tlsa(MX, 25, [2, 1, 2], &[0; 64]);

    let records = usable(find(dns, MX).await);

    assert_eq!((records.usable.len(), records.ignored.len()), (2, 1));
}

#[tokio::test]
async fn without_authenticated_mx_records_or_a_host_name_nothing_is_asked() {
    let dns = Arc::new(authenticated_dns());
    dns.tlsa(MX, 25, [3, 1, 1], &ANY_HASH);
    let lookups = DaneLookups::new(Arc::clone(&dns) as Arc<dyn DnsResolver>);

    assert!(why_not_applicable(lookups.find(MX, 25, false, &[]).await).contains("MX records are not"));
    for host in ["", "bad host", "192.0.2.1"] {
        assert!(why_not_applicable(lookups.find(host, 25, true, &[]).await).contains("not a valid DNS name"));
    }

    assert_eq!(dns.query_count(), 0);
}

#[tokio::test]
async fn an_authenticated_alias_moves_the_records_to_its_target() {
    let dns = authenticated_dns();
    dns.cname(MX, TARGET).address(TARGET, "192.0.2.1").tlsa(TARGET, 25, [3, 1, 1], &ANY_HASH);

    let records = usable(find(dns, MX).await);

    assert_eq!(records.name, "_25._tcp.real.example.net");
    assert_eq!(records.reference_names, [TARGET, MX, NEXT_HOP]);
}

#[tokio::test]
async fn the_original_name_is_asked_when_the_alias_target_has_no_records() {
    let dns = authenticated_dns();
    dns.cname(MX, TARGET).address(TARGET, "192.0.2.1").tlsa(MX, 25, [3, 1, 1], &ANY_HASH);

    let records = usable(find(dns, MX).await);

    assert_eq!(records.name, TLSA_NAME);
    assert_eq!(records.reference_names, [MX, NEXT_HOP]);
}

#[tokio::test]
async fn a_signed_alias_to_an_unsigned_host_keeps_its_own_records() {
    let dns = StaticDns::default();
    dns.cname(MX, TARGET).address(TARGET, "192.0.2.1").tlsa(MX, 25, [3, 1, 1], &ANY_HASH);
    dns.authenticate(&[MX, TLSA_NAME]);

    assert_eq!(usable(find(dns, MX).await).name, TLSA_NAME);
}

#[tokio::test]
async fn every_name_is_listed_once() {
    let dns = authenticated_dns();
    dns.tlsa(MX, 25, [3, 1, 1], &ANY_HASH);

    let found = DaneLookups::new(Arc::new(dns)).find(MX, 25, true, &[MX, "shop.example"]).await;

    assert_eq!(usable(found).reference_names, [MX, "shop.example"]);
}

#[tokio::test]
async fn an_alias_without_dnssec_is_not_followed() {
    let dns = StaticDns::default();
    dns.cname(MX, TARGET).address(TARGET, "192.0.2.1").tlsa(TARGET, 25, [3, 1, 1], &ANY_HASH);

    assert!(why_not_applicable(find(dns, MX).await).contains("not DNSSEC-authenticated"));
}

#[tokio::test]
async fn a_loop_of_aliases_ends() {
    let dns = Answering(|name, record_type| {
        let alias = |name: &str, target: &str| DnsRecord {
            name: name.to_owned(),
            ttl: 300,
            data: RecordData::Cname(target.to_owned()),
        };
        let answers = match record_type {
            RecordType::A => vec![alias("a.example.com", "b.example.com"), alias("b.example.com", "a.example.com")],
            _ => Vec::new(),
        };
        assert!(name.ends_with("example.com"));
        Ok(DnsResponse {
            authenticated: true,
            answers: answers.into(),
            ..DnsResponse::without_answers(ResponseCode::NO_ERROR)
        })
    });

    let found = DaneLookups::new(Arc::new(dns)).find("a.example.com", 25, true, &[]).await;

    assert!(why_not_applicable(found).contains("TLSA records for a.example.com"));
}
