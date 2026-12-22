use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::Clock as _;
use eggmail_dns::{DnsClient, DnsResolver as _, DnsResolverOptions, RecordType, ResponseCode};
use eggmail_testkit::{ManualClock, Random};
use time::macros::datetime;

use crate::servers::{AskedQuery, FakeTransport};

const CAPACITY: usize = 500;
const NAMES: usize = 3000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Found(u32),
    MissingWithTtl(u32),
    Missing,
    Failing,
}

fn kind_of(index: usize) -> Kind {
    match index % 7 {
        0..=3 => Kind::Found([1, 30, 300, 3600, 86_400, 172_800][index / 7 % 6]),
        4 => Kind::MissingWithTtl([10, 60, 600, 86_400][index / 7 % 4]),
        5 => Kind::Missing,
        _ => Kind::Failing,
    }
}

fn lifetime_of(kind: Kind) -> u32 {
    match kind {
        Kind::Found(ttl) => ttl.clamp(5, 86_400),
        Kind::MissingWithTtl(ttl) => ttl.min(300),
        Kind::Missing => 30,
        Kind::Failing => 0,
    }
}

fn number_in(name: &str) -> usize {
    name[1..].split('.').next().and_then(|digits| digits.parse().ok()).expect("a numbered name")
}

fn answer(query: &AskedQuery) -> Vec<u8> {
    let reply = query.reply();
    match kind_of(number_in(&query.name)) {
        Kind::Found(ttl) => reply.address(&query.name, "192.0.2.1").ttl(ttl).build(),
        Kind::MissingWithTtl(ttl) => reply.code(ResponseCode::NAME_ERROR).soa("example.net", 3600, ttl).build(),
        Kind::Missing => reply.code(ResponseCode::NAME_ERROR).build(),
        Kind::Failing => reply.code(ResponseCode::SERVER_FAILURE).build(),
    }
}

fn clock() -> Arc<ManualClock> {
    Arc::new(ManualClock::starting_at(datetime!(2026-01-01 00:00 UTC)))
}

#[tokio::test]
async fn weeks_of_queries_never_see_an_expired_answer_or_a_cache_over_its_capacity() {
    let mut random = Random::new(53);
    let clock = clock();
    let transport = FakeTransport::answering(answer);
    let options = DnsResolverOptions { max_cache_entries: CAPACITY, ..DnsResolverOptions::default() };
    let client = DnsClient::new(transport.clone(), options, clock.clone()).expect("valid options");
    let mut fetched_at: HashMap<usize, Duration> = HashMap::new();
    let (mut hits, mut misses, mut evicted) = (0, 0, 0);
    let queries = 60_000;
    for _ in 0..queries {
        clock.advance(Duration::from_secs(random.in_range(1..90) as u64));
        let index = if random.below(10) < 6 { random.below(120) } else { random.below(NAMES) };
        let calls = transport.calls();
        let response = client.query(&format!("h{index}.example.net"), RecordType::A).await.expect("an answer");
        let kind = kind_of(index);
        let lifetime = lifetime_of(kind);
        let now = clock.monotonic();
        let age = fetched_at.get(&index).map(|at| u32::try_from((now - *at).as_secs()).expect("a short time"));
        assert_eq!(response.is_success(), matches!(kind, Kind::Found(_)));
        assert_eq!(response.is_missing_name(), matches!(kind, Kind::Missing | Kind::MissingWithTtl(_)));
        if transport.calls() == calls {
            hits += 1;
            let age = age.expect("an earlier fetch");
            assert!(age < lifetime, "name {index} was served at age {age}, lifetime {lifetime}");
            assert_eq!(response.ttl, lifetime - age);
        } else {
            misses += 1;
            assert_eq!(response.ttl, lifetime);
            if kind != Kind::Failing {
                evicted += usize::from(age.is_some_and(|age| age < lifetime));
                fetched_at.insert(index, now);
            }
        }

        assert!(client.cached_entry_count() <= CAPACITY);
    }

    assert!(hits > queries / 20, "only {hits} hits");
    assert!(evicted < misses, "{evicted} of {misses}");
}

#[tokio::test]
async fn an_answer_expires_at_the_exact_second_of_its_limited_ttl() {
    let clock = clock();
    let transport = FakeTransport::answering(|query| {
        let ttl = u32::try_from(number_in(&query.name)).expect("a TTL");
        query.reply().address(&query.name, "192.0.2.1").ttl(ttl).build()
    });
    let client = DnsClient::new(transport.clone(), DnsResolverOptions::default(), clock.clone());
    let client = client.expect("valid options");
    let day = 86_400;
    for (served, lifetime) in
        [(1, 5), (5, 5), (30, 30), (3600, 3600), (day, day), (2 * day, day), (2_000_000_000, day)]
    {
        let name = format!("h{served}.example.net");
        let calls = transport.calls();
        let first = client.query(&name, RecordType::A).await.expect("an answer");
        assert_eq!((first.ttl, transport.calls()), (lifetime, calls + 1));
        clock.advance(Duration::from_secs(u64::from(lifetime) - 1));
        client.query(&name, RecordType::A).await.expect("an answer");
        assert_eq!(transport.calls(), calls + 1);
        clock.advance(Duration::from_secs(1));
        client.query(&name, RecordType::A).await.expect("an answer");
        assert_eq!(transport.calls(), calls + 2);
    }

    let calls = transport.calls();
    for _ in 0..365 {
        clock.advance(Duration::from_secs(u64::from(day)));
        client.query("h172800.example.net", RecordType::A).await.expect("an answer");
    }

    assert_eq!(transport.calls(), calls + 365);
}
