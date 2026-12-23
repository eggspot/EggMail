use std::collections::BTreeSet;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};

use eggmail_core::{BoxFuture, SystemClock};
use eggmail_dns::{
    AddressPreference, DnsClient, DnsError, DnsFailure, DnsResolver, DnsResolverOptions, DnsResponse, MxResolution,
    MxResolver, MxResolverOptions, MxStatus, RecordType, ResponseCode, SystemDns,
};
use eggmail_testkit::{Random, StaticDns};

use crate::servers::LoopbackServer;

fn zone(fill: impl FnOnce(&StaticDns)) -> Arc<StaticDns> {
    let dns = StaticDns::default();
    fill(&dns);
    Arc::new(dns)
}

fn resolver_with(dns: &Arc<StaticDns>, options: MxResolverOptions) -> MxResolver {
    MxResolver::new(dns.clone(), options).expect("valid options")
}

fn resolver(dns: &Arc<StaticDns>) -> MxResolver {
    resolver_with(dns, MxResolverOptions::default())
}

fn permissive(dns: &Arc<StaticDns>) -> MxResolver {
    resolver_with(dns, MxResolverOptions { exclude_special_addresses: false, ..MxResolverOptions::default() })
}

fn seeded(dns: &Arc<StaticDns>, seed: u64) -> MxResolver {
    let random = Mutex::new(Random::new(seed));
    let below = move |limit| random.lock().expect("an unpoisoned lock").below(limit);
    MxResolver::with_random(dns.clone(), MxResolverOptions::default(), Arc::new(below)).expect("valid options")
}

fn hosts(resolution: &MxResolution) -> Vec<&str> {
    resolution.exchangers.iter().map(|exchanger| exchanger.host.as_str()).collect()
}

fn addresses(found: &[IpAddr]) -> Vec<String> {
    found.iter().map(IpAddr::to_string).collect()
}

#[tokio::test]
async fn hosts_come_in_order_of_preference_with_their_addresses() {
    let dns = zone(|dns| {
        dns.mx("example.com", 20, "backup.example.com")
            .mx("example.com", 10, "mail.example.com")
            .address("mail.example.com", "192.0.2.10")
            .address("mail.example.com", "2001:db8::10")
            .address("backup.example.com", "192.0.2.20");
    });
    let resolution = resolver(&dns).resolve("Example.COM").await;
    assert_eq!((resolution.status, resolution.is_implicit), (MxStatus::Resolved, false));
    assert_eq!(hosts(&resolution), ["mail.example.com", "backup.example.com"]);
    assert_eq!((resolution.exchangers[0].preference, resolution.exchangers[1].preference), (10, 20));
    assert_eq!(addresses(&resolution.exchangers[0].addresses), ["192.0.2.10", "2001:db8::10"]);
}

#[tokio::test]
async fn hosts_of_equal_preference_are_shuffled() {
    let dns = zone(|dns| {
        dns.mx("example.com", 5, "first.example.com").address("first.example.com", "192.0.2.99");
        for index in 0..5 {
            let host = format!("mx{index}.example.com");
            dns.mx("example.com", 10, &host).address(&host, &format!("192.0.2.{}", index + 1));
        }
    });
    let mut orders = BTreeSet::new();
    for seed in 0..30 {
        let (once, again) =
            (seeded(&dns, seed).resolve("example.com").await, seeded(&dns, seed).resolve("example.com").await);
        assert_eq!(once, again);
        assert_eq!(hosts(&once)[0], "first.example.com");
        assert_eq!(hosts(&once).into_iter().collect::<BTreeSet<_>>().len(), 6);
        orders.insert(hosts(&once).join(","));
    }

    assert!(orders.len() > 5);
}

#[tokio::test]
async fn equal_hosts_share_the_load() {
    let dns = zone(|dns| {
        for (host, address) in [("a.example.com", "192.0.2.1"), ("b.example.com", "192.0.2.2")] {
            dns.mx("example.com", 10, host).address(host, address);
        }
    });
    let resolver = seeded(&dns, 7);
    let mut a_first = 0;
    for _ in 0..400 {
        a_first += usize::from(hosts(&resolver.resolve("example.com").await)[0] == "a.example.com");
    }

    assert!((140..=260).contains(&a_first), "{a_first}");
}

#[tokio::test]
async fn a_null_mx_refuses_mail_unless_a_real_one_stands_beside_it() {
    let dns = zone(|dns| {
        dns.mx("none.example", 0, ".").address("none.example", "192.0.2.1");
        dns.mx("odd.example", 0, ".").mx("odd.example", 10, "mail.odd.example");
        dns.address("mail.odd.example", "192.0.2.1");
    });
    let refused = resolver(&dns).resolve("none.example").await;
    assert_eq!((refused.status, refused.exchangers.len()), (MxStatus::NullMx, 0));
    assert!(refused.detail.is_some());
    assert_eq!(dns.query_count_of("none.example", RecordType::A), 0);
    assert_eq!(hosts(&resolver(&dns).resolve("odd.example").await), ["mail.odd.example"]);
}

#[tokio::test]
async fn a_domain_without_mx_is_its_own_mail_host() {
    let dns = zone(|dns| {
        dns.address("example.com", "192.0.2.1").address("example.com", "2001:db8::1");
        dns.txt("text.example", "v=spf1 -all");
    });
    let resolution = resolver(&dns).resolve("example.com").await;
    assert_eq!((resolution.status, resolution.is_implicit), (MxStatus::Resolved, true));
    assert_eq!(hosts(&resolution), ["example.com"]);
    assert_eq!((resolution.exchangers[0].preference, resolution.exchangers[0].addresses.len()), (0, 2));
    let without_address = resolver(&dns).resolve("text.example").await;
    assert_eq!((without_address.status, without_address.is_implicit), (MxStatus::NoMailHost, false));
}

#[tokio::test]
async fn missing_and_invalid_domains_do_not_exist() {
    let dns = zone(|_| {});
    assert_eq!(resolver(&dns).resolve("nope.example").await.status, MxStatus::NonExistentDomain);
    let asked = dns.query_count();
    for domain in ["", ".", "bad domain", "a..b"] {
        assert_eq!(resolver(&dns).resolve(domain).await.status, MxStatus::NonExistentDomain, "{domain}");
    }

    assert_eq!(dns.query_count(), asked);
}

#[tokio::test]
async fn an_international_domain_is_looked_up_as_punycode() {
    let dns = zone(|dns| {
        dns.mx("xn--bcher-kva.example", 10, "mail.example.net").address("mail.example.net", "192.0.2.1");
    });
    assert_eq!(resolver(&dns).resolve("Bücher.example").await.status, MxStatus::Resolved);
}

struct UnreachableDns;

impl DnsResolver for UnreachableDns {
    fn query<'a>(&'a self, _: &'a str, _: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        Box::pin(std::future::ready(Err(DnsError::new(DnsFailure::Timeout, "no answer in time"))))
    }
}

#[tokio::test]
async fn failed_lookups_are_temporary() {
    let unreachable = MxResolver::new(Arc::new(UnreachableDns), MxResolverOptions::default()).expect("valid options");
    let resolution = unreachable.resolve("example.com").await;
    assert_eq!(resolution.status, MxStatus::TemporaryFailure);
    assert!(resolution.detail.is_some_and(|detail| detail.contains("no answer in time")));

    let dns = zone(|dns| {
        dns.fail("failing.example", RecordType::MX);
        dns.mx("example.com", 10, "mail.example.com");
        dns.fail("mail.example.com", RecordType::A).fail("mail.example.com", RecordType::AAAA);
    });
    for domain in ["failing.example", "example.com"] {
        assert_eq!(resolver(&dns).resolve(domain).await.status, MxStatus::TemporaryFailure, "{domain}");
    }
}

#[tokio::test]
async fn one_usable_address_is_enough() {
    let dns = zone(|dns| {
        dns.mx("hosts.example", 10, "broken.example").mx("hosts.example", 20, "ok.example");
        dns.fail("broken.example", RecordType::A).fail("broken.example", RecordType::AAAA);
        dns.address("ok.example", "192.0.2.2").fail("ok.example", RecordType::AAAA);
    });
    let resolution = resolver(&dns).resolve("hosts.example").await;
    assert_eq!((resolution.status, hosts(&resolution)), (MxStatus::Resolved, vec!["ok.example"]));
    assert_eq!(addresses(&resolution.exchangers[0].addresses), ["192.0.2.2"]);
}

#[tokio::test]
async fn mx_hosts_without_an_address_are_no_mail_host() {
    let dns = zone(|dns| {
        dns.mx("text.example", 10, "mail.text.example").txt("mail.text.example", "x");
        dns.mx("missing.example", 10, "gone.missing.example");
    });
    for domain in ["text.example", "missing.example"] {
        assert_eq!(resolver(&dns).resolve(domain).await.status, MxStatus::NoMailHost, "{domain}");
    }
}

#[tokio::test]
async fn an_mx_host_may_be_a_cname_unless_that_is_forbidden() {
    let dns = zone(|dns| {
        dns.mx("example.com", 10, "mail.example.com").cname("mail.example.com", "real.example.net");
        dns.address("real.example.net", "192.0.2.4");
        dns.mx("loop.example", 10, "a.loop.example");
        dns.cname("a.loop.example", "b.loop.example").cname("b.loop.example", "a.loop.example");
    });
    let resolution = resolver(&dns).resolve("example.com").await;
    let exchanger = &resolution.exchangers[0];
    assert!(exchanger.is_resolved_via_cname);
    assert_eq!(
        (exchanger.host.as_str(), addresses(&exchanger.addresses)),
        ("mail.example.com", vec!["192.0.2.4".to_owned()])
    );
    let strict = MxResolverOptions { allow_cname_exchanger: false, ..MxResolverOptions::default() };
    assert_eq!(resolver_with(&dns, strict).resolve("example.com").await.status, MxStatus::NoMailHost);
    assert_ne!(resolver(&dns).resolve("loop.example").await.status, MxStatus::Resolved);
}

#[tokio::test]
async fn hosts_and_addresses_are_limited() {
    let dns = zone(|dns| {
        for index in 0..30 {
            let host = format!("mx{index}.example.com");
            dns.mx("example.com", index, &host);
            (1..=12).chain([1]).for_each(|last| {
                dns.address(&host, &format!("192.0.2.{last}"));
            });
        }
    });
    let options = MxResolverOptions { max_mx_hosts: 3, max_addresses_per_host: 5, ..MxResolverOptions::default() };
    let resolution = resolver_with(&dns, options).resolve("example.com").await;
    assert_eq!(hosts(&resolution), ["mx0.example.com", "mx1.example.com", "mx2.example.com"]);
    let distinct: BTreeSet<_> = resolution.exchangers[0].addresses.iter().collect();
    assert_eq!((resolution.exchangers[0].addresses.len(), distinct.len()), (5, 5));
    assert_eq!(dns.query_count_of("mx3.example.com", RecordType::A), 0);
}

#[tokio::test]
async fn the_address_preference_sets_order_and_families() {
    let cases: [(AddressPreference, &[&str]); 4] = [
        (AddressPreference::Ipv4First, &["192.0.2.1", "192.0.2.2", "2001:db8::1"]),
        (AddressPreference::Ipv6First, &["2001:db8::1", "192.0.2.1", "192.0.2.2"]),
        (AddressPreference::Ipv4Only, &["192.0.2.1", "192.0.2.2"]),
        (AddressPreference::Ipv6Only, &["2001:db8::1"]),
    ];
    for (address_preference, expected) in cases {
        let dns = zone(|dns| {
            dns.mx("example.com", 10, "mail.example.com").address("mail.example.com", "2001:db8::1");
            dns.address("mail.example.com", "192.0.2.1").address("mail.example.com", "192.0.2.2");
        });
        let options = MxResolverOptions { address_preference, ..MxResolverOptions::default() };
        let resolution = resolver_with(&dns, options).resolve("example.com").await;
        assert_eq!(addresses(&resolution.exchangers[0].addresses), expected);
        let asked_for_v6 = dns.query_count_of("mail.example.com", RecordType::AAAA) > 0;
        assert_eq!(asked_for_v6, address_preference != AddressPreference::Ipv4Only);
    }
}

#[tokio::test]
async fn special_addresses_are_dropped_unless_allowed() {
    let dns = zone(|dns| {
        dns.mx("example.com", 10, "evil.example.com").mx("example.com", 20, "good.example.com");
        for address in ["127.0.0.1", "0.0.0.0", "224.0.0.1", "255.255.255.255", "::1", "::", "ff02::1"] {
            dns.address("evil.example.com", address);
        }

        dns.address("good.example.com", "93.184.216.34");
    });
    assert_eq!(hosts(&resolver(&dns).resolve("example.com").await), ["good.example.com"]);
    assert_eq!(permissive(&dns).resolve("example.com").await.exchangers.len(), 2);
}

#[tokio::test]
async fn a_recipient_domain_cannot_point_into_an_internal_network() {
    let internal = [
        "10.1.2.3",
        "172.16.0.9",
        "192.168.1.1",
        "169.254.169.254",
        "100.64.0.1",
        "fd00::1",
        "fe80::1",
        "fec0::1",
        "64:ff9b::a00:1",
        "2002:a00:1::",
        "198.18.0.1",
        "198.19.255.254",
        "192.88.99.1",
        "100.100.100.200",
        "::ffff:10.0.0.1",
        "::8.8.8.8",
        "::ffff:0:10.0.0.1",
        "64:ff9b:1::1",
        "2001::1",
        "100::1",
    ];
    for address in internal {
        let dns = zone(|dns| {
            dns.mx("evil.example", 10, "mx.evil.example").mx("evil.example", 20, "mx2.evil.example");
            dns.address("mx.evil.example", address).address("mx2.evil.example", "93.184.216.35");
            dns.address("own.example", address);
        });
        assert_eq!(hosts(&resolver(&dns).resolve("evil.example").await), ["mx2.evil.example"], "{address}");
        let own = resolver(&dns).resolve("own.example").await;
        assert_eq!(own.status, MxStatus::AddressesRefused, "{address}");
        assert_eq!(permissive(&dns).resolve("evil.example").await.exchangers.len(), 2, "{address}");
    }
}

#[tokio::test]
async fn documentation_addresses_count_as_public() {
    for address in ["192.0.2.1", "198.51.100.7", "203.0.113.9", "2001:db8::1"] {
        let dns = zone(|dns| {
            dns.mx("doc.example", 10, "mx.doc.example").address("mx.doc.example", address);
        });
        let resolution = resolver(&dns).resolve("doc.example").await;
        assert_eq!(addresses(&resolution.exchangers[0].addresses), [address]);
    }
}

#[tokio::test]
async fn refused_addresses_are_told_apart_from_missing_ones() {
    let dns = zone(|dns| {
        dns.mx("refused.example", 10, "a.refused.example").mx("refused.example", 20, "b.refused.example");
        dns.address("a.refused.example", "10.0.0.1").address("b.refused.example", "127.0.0.1");
        dns.mx("empty.example", 10, "a.empty.example");
        dns.mx("mixed.example", 10, "a.mixed.example").mx("mixed.example", 20, "b.mixed.example");
        dns.address("a.mixed.example", "10.0.0.1");
        dns.mx("temporary.example", 10, "a.temporary.example").mx("temporary.example", 20, "b.temporary.example");
        dns.address("a.temporary.example", "10.0.0.1").fail("b.temporary.example", RecordType::A);
    });
    let cases = [
        ("refused.example", MxStatus::AddressesRefused),
        ("empty.example", MxStatus::NoMailHost),
        ("mixed.example", MxStatus::AddressesRefused),
        ("temporary.example", MxStatus::TemporaryFailure),
    ];
    for (domain, status) in cases {
        assert_eq!(resolver(&dns).resolve(domain).await.status, status, "{domain}");
    }

    assert_eq!(permissive(&dns).resolve("refused.example").await.status, MxStatus::Resolved);
}

#[tokio::test]
async fn a_host_chosen_by_the_operator_may_be_internal() {
    let dns = zone(|dns| {
        dns.address("relay.corp.example", "10.1.2.3").address("relay.corp.example", "127.0.0.1");
    });
    let host = resolver(&dns).resolve_host("relay.corp.example").await;
    assert_eq!(addresses(&host.addresses), ["10.1.2.3"]);
}

#[tokio::test]
async fn a_single_host_reports_its_status() {
    let dns = zone(|dns| {
        dns.address("h.example", "192.0.2.1").txt("t.example", "x").fail("f.example", RecordType::A);
    });
    let cases = [
        ("h.example", MxStatus::Resolved),
        ("t.example", MxStatus::NoMailHost),
        ("nope.example", MxStatus::NonExistentDomain),
        ("f.example", MxStatus::TemporaryFailure),
        ("", MxStatus::NonExistentDomain),
    ];
    for (host, status) in cases {
        assert_eq!(resolver(&dns).resolve_host(host).await.status, status, "{host}");
    }
}

#[tokio::test]
async fn a_resolution_is_authenticated_when_the_mx_answer_was() {
    for is_authenticated in [true, false] {
        let dns = zone(|dns| {
            dns.set_authenticated(is_authenticated);
            dns.mx("example.com", 10, "mx.example.com").address("mx.example.com", "192.0.2.10");
            dns.address("without-mx.example", "192.0.2.11");
        });
        for domain in ["example.com", "without-mx.example"] {
            assert_eq!(resolver(&dns).resolve(domain).await.is_authenticated, is_authenticated, "{domain}");
        }
    }
}

#[tokio::test]
async fn a_domain_that_is_an_alias_is_known_by_its_target_too() {
    let dns = zone(|dns| {
        dns.cname("shop.example", "www.shop.example").cname("www.shop.example", "example.com");
        dns.mx("example.com", 10, "mx.example.com").address("mx.example.com", "192.0.2.10");
    });
    let of_alias = resolver(&dns).resolve("shop.example").await;
    assert_eq!((hosts(&of_alias), of_alias.canonical_domain.as_deref()), (vec!["mx.example.com"], Some("example.com")));
    assert_eq!(resolver(&dns).resolve("example.com").await.canonical_domain, None);
}

#[test]
fn limits_of_zero_are_refused() {
    let options = MxResolverOptions { max_mx_hosts: 0, ..MxResolverOptions::default() };
    assert!(MxResolver::new(zone(|_| {}), options).is_err());
}

#[tokio::test]
async fn mail_hosts_are_found_over_the_network() {
    let server = LoopbackServer::start(|received| {
        let query = &received.query;
        let reply = query.reply();
        let reply = match (query.name.as_str(), query.record_type) {
            ("example.com", RecordType::MX) => {
                reply.mx("example.com", 20, "b.example.com").mx("example.com", 10, "a.example.com")
            }
            ("a.example.com", RecordType::A) => reply.address("a.example.com", "192.0.2.1"),
            ("b.example.com", RecordType::AAAA) => reply.address("b.example.com", "2001:db8::2"),
            ("a.example.com" | "b.example.com", _) => reply.soa("example.com", 60, 60),
            _ => reply.code(ResponseCode::NAME_ERROR),
        };
        vec![reply.build()]
    })
    .await;
    let options = DnsResolverOptions { servers: vec![server.address], ..DnsResolverOptions::default() };
    let client = DnsClient::over_network(options, Arc::new(SystemClock)).expect("valid options");
    let resolver = MxResolver::new(Arc::new(client), MxResolverOptions::default()).expect("valid options");
    let resolution = resolver.resolve("example.com").await;
    assert_eq!(hosts(&resolution), ["a.example.com", "b.example.com"]);
    assert_eq!(addresses(&resolution.exchangers[1].addresses), ["2001:db8::2"]);
}

#[tokio::test]
async fn real_names_resolve_when_live_tests_are_on() {
    if std::env::var_os("EGGMAIL_TEST_LIVE_DNS").is_none_or(|value| value != "1") {
        return;
    }

    let system = SystemDns::discover("/etc/resolv.conf".as_ref(), &[], true);
    let client = DnsClient::over_network(DnsResolverOptions::for_system(system), Arc::new(SystemClock));
    let client = Arc::new(client.expect("valid options"));
    let resolver = MxResolver::new(client.clone(), MxResolverOptions::default()).expect("valid options");
    assert_eq!(resolver.resolve("gmail.com").await.status, MxStatus::Resolved);
    let missing = client.query("this-name-does-not-exist-eggmail.example.com", RecordType::A).await;
    assert!(missing.expect("an answer").is_missing_name());
}
