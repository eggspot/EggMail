use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eggmail_core::futures::join_all;
use eggmail_dns::wire::{FLAG_AUTHENTIC_DATA, FLAG_RECURSION_DESIRED, Header};
use eggmail_dns::{
    DnsClient, DnsError, DnsFailure, DnsRecord, DnsResolver as _, DnsResolverOptions, DnsResponse, RecordType,
    ResponseCode,
};
use eggmail_testkit::ManualClock;
use time::macros::datetime;
use tokio::sync::Semaphore;

use crate::packets::Packet;
use crate::servers::{AskedQuery, FakeTransport};

struct Fixture {
    client: DnsClient,
    transport: Arc<FakeTransport>,
    clock: Arc<ManualClock>,
}

impl Fixture {
    fn new(transport: Arc<FakeTransport>, options: DnsResolverOptions) -> Self {
        let clock = Arc::new(ManualClock::starting_at(datetime!(2026-01-01 00:00 UTC)));
        let client = DnsClient::new(transport.clone(), options, clock.clone()).expect("valid options");
        Self { client, transport, clock }
    }

    fn answering(answer: impl Fn(&AskedQuery) -> Vec<u8> + Send + Sync + 'static) -> Self {
        Self::new(FakeTransport::answering(answer), options())
    }

    async fn ask(&self, name: &str) -> DnsResponse {
        self.query(name, RecordType::A).await.expect("an answer")
    }

    async fn query(&self, name: &str, record_type: RecordType) -> Result<DnsResponse, DnsError> {
        self.client.query(name, record_type).await
    }

    async fn failure(&self, name: &str) -> DnsFailure {
        self.query(name, RecordType::A).await.expect_err("a failed query").failure
    }

    fn wait_seconds(&self, seconds: u64) {
        self.clock.advance(Duration::from_secs(seconds));
    }

    fn calls(&self) -> usize {
        self.transport.calls()
    }
}

fn options() -> DnsResolverOptions {
    DnsResolverOptions { min_cache_ttl: Duration::ZERO, ..DnsResolverOptions::default() }
}

fn names(answers: &[DnsRecord]) -> Vec<&str> {
    answers.iter().map(|record| record.name.as_str()).collect()
}

fn addresses(answers: &[DnsRecord]) -> Vec<String> {
    answers.iter().filter_map(|record| record.address()).map(|address| address.to_string()).collect()
}

#[tokio::test]
async fn the_second_answer_comes_from_the_cache_with_the_time_that_is_left() {
    let dns = Fixture::answering(AskedQuery::echo);
    let first = dns.ask("Example.COM").await;
    assert_eq!(
        (first.code, first.ttl, addresses(&first.answers)),
        (ResponseCode::NO_ERROR, 300, vec!["192.0.2.1".to_owned()])
    );
    dns.wait_seconds(100);
    assert_eq!(dns.ask("example.com.").await.ttl, 200);
    assert_eq!((dns.calls(), dns.client.cached_entry_count()), (1, 1));
    dns.wait_seconds(199);
    dns.ask("example.com").await;
    assert_eq!(dns.calls(), 1);
    dns.wait_seconds(1);
    dns.ask("example.com").await;
    assert_eq!(dns.calls(), 2);
}

#[tokio::test]
async fn setting_the_wall_clock_back_does_not_keep_an_answer_alive() {
    let dns = Fixture::answering(AskedQuery::echo);
    dns.ask("example.com").await;
    dns.clock.set_wall_clock(datetime!(2025-12-31 23:00 UTC));
    dns.wait_seconds(300);
    dns.ask("example.com").await;
    assert_eq!(dns.calls(), 2);
}

#[tokio::test]
async fn a_missing_name_is_remembered_for_the_soa_minimum_up_to_a_limit() {
    let missing = |minimum| {
        Fixture::answering(move |query| {
            query.reply().code(ResponseCode::NAME_ERROR).soa("example.com", 86_400, minimum).build()
        })
    };
    let dns = missing(60);
    let response = dns.ask("nope.example.com").await;
    assert!(response.is_missing_name() && !response.is_success() && response.answers.is_empty());
    assert_eq!(response.ttl, 60);
    dns.wait_seconds(59);
    assert!(dns.ask("nope.example.com").await.is_missing_name());
    assert_eq!(dns.calls(), 1);
    dns.wait_seconds(1);
    dns.ask("nope.example.com").await;
    assert_eq!(dns.calls(), 2);
    assert_eq!(missing(86_400).ask("nope.example.com").await.ttl, 300);
}

#[tokio::test]
async fn an_answer_without_data_is_remembered_for_the_default_time() {
    let dns = Fixture::answering(|query| query.reply().build());
    let response = dns.ask("example.com").await;
    assert!(response.is_success() && response.answers.is_empty());
    assert_eq!(response.ttl, 30);
    dns.ask("example.com").await;
    assert_eq!(dns.calls(), 1);
}

#[tokio::test]
async fn an_answer_that_may_not_be_kept_is_asked_for_again() {
    let dns = Fixture::answering(|query| query.reply().address(&query.name, "192.0.2.1").ttl(0).build());
    dns.ask("a.example").await;
    dns.ask("a.example").await;
    assert_eq!(dns.calls(), 2);
}

#[tokio::test]
async fn error_codes_are_returned_and_not_remembered() {
    let codes = [
        ResponseCode::FORMAT_ERROR,
        ResponseCode::SERVER_FAILURE,
        ResponseCode::NOT_IMPLEMENTED,
        ResponseCode::REFUSED,
    ];
    for code in codes {
        let transport = FakeTransport::answering(move |query| query.reply().code(code).build());
        let dns = Fixture::new(transport, DnsResolverOptions { edns_udp_payload_size: None, ..options() });
        for asked in 1..=2 {
            let response = dns.ask("example.com").await;
            assert_eq!((response.code, response.is_conclusive(), dns.calls()), (code, false, asked));
        }
    }
}

#[tokio::test]
async fn a_failed_exchange_is_an_error_and_not_remembered() {
    let is_down = Arc::new(AtomicBool::new(true));
    let down = Arc::clone(&is_down);
    let transport = FakeTransport::with(move |query| {
        if down.load(Ordering::SeqCst) { Err(DnsError::new(DnsFailure::Network, "down")) } else { Ok(query.echo()) }
    });
    let dns = Fixture::new(transport, options());
    assert_eq!(dns.failure("example.com").await, DnsFailure::Network);
    is_down.store(false, Ordering::SeqCst);
    assert!(dns.ask("example.com").await.is_success());
}

#[tokio::test]
async fn a_transport_that_panics_fails_the_query_and_the_next_one_starts_afresh() {
    let has_panicked = AtomicBool::new(false);
    let transport = FakeTransport::with(move |query| {
        assert!(has_panicked.swap(true, Ordering::SeqCst), "the first query panics on purpose");
        Ok(query.echo())
    });
    let dns = Fixture::new(transport, options());
    assert_eq!(dns.failure("example.com").await, DnsFailure::Unspecified);
    assert!(dns.ask("example.com").await.is_success());
}

#[tokio::test(start_paused = true)]
async fn a_transport_that_never_answers_is_cut_off() {
    let dns = Fixture::new(FakeTransport::waiting(|_| Box::pin(std::future::pending())), options());
    assert_eq!(dns.failure("example.com").await, DnsFailure::Timeout);
}

fn gated(
    answer: impl Fn(&AskedQuery) -> Result<Vec<u8>, DnsError> + Send + Sync + 'static,
) -> (Fixture, Arc<Semaphore>) {
    let gate = Arc::new(Semaphore::new(0));
    let opened = Arc::clone(&gate);
    let answer = Arc::new(answer);
    let transport = FakeTransport::waiting(move |query| {
        let (gate, answer) = (Arc::clone(&opened), Arc::clone(&answer));
        Box::pin(async move {
            gate.acquire().await.expect("an open semaphore").forget();
            answer(&query)
        })
    });
    (Fixture::new(transport, options()), gate)
}

#[tokio::test]
async fn callers_with_the_same_question_share_one_exchange_and_its_result() {
    for is_down in [false, true] {
        let (dns, gate) =
            gated(
                move |query| {
                    if is_down { Err(DnsError::new(DnsFailure::Network, "down")) } else { Ok(query.echo()) }
                },
            );
        let callers = join_all((0..50).map(|_| dns.client.query("example.com", RecordType::A)));
        let other = dns.client.query("example.com", RecordType::AAAA);
        let open = async {
            tokio::task::yield_now().await;
            gate.add_permits(2);
        };
        let (results, other, ()) = tokio::join!(callers, other, open);
        assert_eq!(dns.calls(), 2);
        assert_eq!(other.is_err(), is_down);
        assert!(results.iter().all(|result| *result == results[0] && result.is_err() == is_down));
    }
}

#[tokio::test]
async fn a_caller_that_gives_up_does_not_disturb_the_others() {
    let (dns, gate) = gated(|query| Ok(query.echo()));
    let mut impatient = dns.client.query("example.com", RecordType::A);
    tokio::select! {
        biased;
        _ = &mut impatient => panic!("answered before the gate opened"),
        () = tokio::task::yield_now() => {}
    }

    drop(impatient);
    gate.add_permits(1);
    assert!(dns.ask("example.com").await.is_success());
    dns.ask("example.com").await;
    assert_eq!(dns.calls(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn parallel_callers_ask_for_each_name_once() {
    let dns = Arc::new(Fixture::answering(AskedQuery::echo));
    let callers = (0..2000).map(|index| {
        let dns = Arc::clone(&dns);
        tokio::spawn(async move { dns.ask(&format!("host{}.example.com", index % 20)).await.is_success() })
    });
    for caller in callers.collect::<Vec<_>>() {
        assert!(caller.await.expect("a finished task"));
    }

    assert_eq!(dns.calls(), 20);
}

#[tokio::test]
async fn a_cname_chain_in_one_response_is_part_of_the_answer() {
    let dns = Fixture::answering(|query| {
        let reply = query.reply().cname("www.example.com", "a.cdn.example.net").ttl(100);
        let reply = reply.cname("a.cdn.example.net", "b.cdn.example.net").ttl(50);
        reply.address("b.cdn.example.net", "198.51.100.1").ttl(200).build()
    });
    let response = dns.ask("www.example.com").await;
    assert_eq!(names(&response.answers), ["www.example.com", "a.cdn.example.net", "b.cdn.example.net"]);
    assert_eq!((response.ttl, dns.calls()), (50, 1));
}

#[tokio::test]
async fn a_cname_the_server_did_not_follow_is_followed_by_the_client() {
    let dns = Fixture::answering(|query| match query.name.as_str() {
        "www.example.com" => query.reply().cname("www.example.com", "edge.example.net").ttl(100).build(),
        _ => query.reply().address("edge.example.net", "198.51.100.1").ttl(200).build(),
    });
    let response = dns.ask("www.example.com").await;
    assert_eq!(names(&response.answers), ["www.example.com", "edge.example.net"]);
    assert_eq!((response.ttl, dns.calls()), (100, 2));
}

#[tokio::test]
async fn a_cname_may_lead_to_a_missing_name_or_to_no_data() {
    let missing = Fixture::answering(|query| match query.name.as_str() {
        "www.example.com" => query.reply().cname("www.example.com", "gone.example.net").build(),
        _ => query.reply().code(ResponseCode::NAME_ERROR).soa("example.net", 100, 20).build(),
    });
    let response = missing.ask("www.example.com").await;
    assert!(response.is_missing_name());
    assert_eq!(names(&response.answers), ["www.example.com"]);

    let empty = Fixture::answering(|query| {
        query.reply().cname("www.example.com", "edge.example.net").soa("example.net", 100, 20).build()
    });
    let response = empty.query("www.example.com", RecordType::MX).await.expect("an answer");
    assert!(response.is_success());
    assert_eq!((response.answers.len(), response.ttl, empty.calls()), (1, 20, 1));
}

#[tokio::test]
async fn cname_loops_are_errors() {
    let in_one_response = Fixture::answering(|query| {
        query.reply().cname("a.example", "b.example").cname("b.example", "a.example").build()
    });
    assert_eq!(in_one_response.failure("a.example").await, DnsFailure::ResolutionLimit);

    let over_two_queries = Fixture::answering(|query| {
        let target = if query.name == "a.example" { "b.example" } else { "a.example" };
        query.reply().cname(&query.name, target).build()
    });
    assert_eq!(over_two_queries.failure("a.example").await, DnsFailure::ResolutionLimit);
    assert_eq!(over_two_queries.calls(), 2);

    let to_itself = Fixture::answering(|query| query.reply().cname("a.example", "a.example").build());
    assert_eq!(to_itself.failure("a.example").await, DnsFailure::ResolutionLimit);
}

#[tokio::test]
async fn the_length_of_a_cname_chain_is_limited() {
    for (length, is_allowed) in [(8, true), (9, false)] {
        let dns = Fixture::answering(move |query| {
            let step = |reply: Packet, i| reply.cname(&format!("n{i}.example"), &format!("n{}.example", i + 1));
            let chain = (0..length).fold(query.reply(), step);
            chain.address(&format!("n{length}.example"), "192.0.2.1").build()
        });
        let result = dns.query("n0.example", RecordType::A).await;
        assert_eq!(result.is_ok(), is_allowed, "{length}");
    }

    let over_queries = Fixture::answering(|query| {
        let number: usize = query.name[1..].split('.').next().and_then(|n| n.parse().ok()).expect("a number");
        query.reply().cname(&query.name, &format!("n{}.example", number + 1)).build()
    });
    assert_eq!(over_queries.failure("n0.example").await, DnsFailure::ResolutionLimit);
    assert_eq!(over_queries.calls(), 9);
}

#[tokio::test]
async fn cname_and_any_questions_are_not_followed() {
    let dns = Fixture::answering(|query| {
        let reply = query.reply().cname("www.example.com", "edge.example.net");
        reply.address("www.example.com", "192.0.2.1").build()
    });
    for (record_type, answers) in [(RecordType::CNAME, 1), (RecordType::ANY, 2)] {
        let response = dns.query("www.example.com", record_type).await.expect("an answer");
        assert_eq!(response.answers.len(), answers);
    }

    assert_eq!(dns.calls(), 2);
}

#[tokio::test]
async fn records_nobody_asked_for_are_dropped() {
    let dns = Fixture::answering(|query| {
        let reply = query.reply().address("example.com", "192.0.2.1").address("bank.example", "203.0.113.66");
        reply.address("example.com", "2001:db8::1").cname("other.example", "example.com").build()
    });
    assert_eq!(addresses(&dns.ask("example.com").await.answers), ["192.0.2.1"]);
    assert_eq!(addresses(&dns.ask("bank.example").await.answers), ["203.0.113.66"]);
    assert_eq!(dns.calls(), 2);
}

#[tokio::test]
async fn a_response_that_does_not_belong_to_the_query_is_refused() {
    type Forgery = fn(&AskedQuery) -> Vec<u8>;
    let cases: [(&str, Forgery, DnsFailure); 8] = [
        (
            "another id",
            |query| {
                let mut reply = query.reply().address(&query.name, "192.0.2.1");
                reply.id ^= 0x1000;
                reply.build()
            },
            DnsFailure::ResponseMismatch,
        ),
        (
            "another name",
            |query| Packet::response(query.id(), "evil.example", RecordType::A).build(),
            DnsFailure::ResponseMismatch,
        ),
        (
            "another type",
            |query| Packet::response(query.id(), &query.name, RecordType::MX).build(),
            DnsFailure::ResponseMismatch,
        ),
        (
            "a query",
            |query| {
                let mut reply = query.reply();
                reply.flags = 0x0100;
                reply.build()
            },
            DnsFailure::ResponseMismatch,
        ),
        ("truncated", |query| query.reply().truncated().build(), DnsFailure::ResponseMismatch),
        ("no question", |query| query.reply().without_question().build(), DnsFailure::ResponseMismatch),
        ("garbage", |_| vec![1, 2, 3], DnsFailure::ResponseMismatch),
        ("bad data", |query| query.reply().raw(&query.name, 1, &[1, 2, 3]).build(), DnsFailure::MalformedResponse),
    ];
    for (difference, forgery, failure) in cases {
        assert_eq!(Fixture::answering(forgery).failure("example.com").await, failure, "{difference}");
    }
}

#[tokio::test]
async fn an_answer_is_authenticated_only_when_the_server_is_trusted_and_every_step_was() {
    let authentic: fn(&AskedQuery) -> Vec<u8> =
        |query| query.reply().authentic().address(&query.name, "192.0.2.1").build();
    let partly: fn(&AskedQuery) -> Vec<u8> = |query| match query.name.as_str() {
        "example.com" => query.reply().authentic().cname(&query.name, "edge.example.net").build(),
        _ => query.echo(),
    };
    let cases =
        [(authentic, false, false), (authentic, true, true), (AskedQuery::echo, true, false), (partly, true, false)];
    for (answer, trust_authenticated_data, expected) in cases {
        let options = DnsResolverOptions { trust_authenticated_data, ..options() };
        let dns = Fixture::new(FakeTransport::answering(answer), options);
        assert_eq!(dns.ask("example.com").await.authenticated, expected);
    }
}

#[tokio::test]
async fn the_flags_of_a_query_follow_the_options() {
    for is_secure in [true, false] {
        let options =
            DnsResolverOptions { request_dnssec_ok: is_secure, trust_authenticated_data: is_secure, ..options() };
        let dns = Fixture::new(FakeTransport::answering(AskedQuery::echo), options);
        dns.ask("example.com").await;
        let query = &dns.transport.queries()[0].bytes;
        let header = Header::read(query).expect("a header");
        assert!(header.has(FLAG_RECURSION_DESIRED));
        assert_eq!(header.has(FLAG_AUTHENTIC_DATA), is_secure);
        let dnssec_ok = query[query.len() - 4] == 0x80;
        assert_eq!(dnssec_ok, is_secure);
    }
}

#[tokio::test]
async fn a_server_that_refuses_edns_is_asked_without_it() {
    let dns = Fixture::answering(|query| {
        if query.has_edns() { query.reply().code(ResponseCode::FORMAT_ERROR).build() } else { query.echo() }
    });
    assert!(dns.ask("example.com").await.is_success());
    let edns: Vec<bool> = dns.transport.queries().iter().map(AskedQuery::has_edns).collect();
    assert_eq!(edns, [true, false]);

    let options = DnsResolverOptions { edns_udp_payload_size: None, request_dnssec_ok: true, ..options() };
    let without = Fixture::new(FakeTransport::answering(AskedQuery::echo), options);
    without.ask("example.com").await;
    assert!(!without.transport.queries()[0].has_edns());
}

#[tokio::test]
async fn an_invalid_name_does_not_exist_and_is_never_sent() {
    let dns = Fixture::answering(AskedQuery::echo);
    let long = format!("{}.example", "a".repeat(70));
    for name in ["a..b", "bad name.example", "x\\y.example", &long] {
        assert!(dns.ask(name).await.is_missing_name(), "{name}");
    }

    assert_eq!(dns.calls(), 0);
}

#[tokio::test]
async fn an_international_name_is_sent_as_punycode() {
    let dns = Fixture::answering(AskedQuery::echo);
    dns.ask("Bücher.Example").await;
    assert_eq!(dns.transport.queries()[0].name, "xn--bcher-kva.example");
}

#[tokio::test]
async fn the_least_recently_used_answer_leaves_a_full_cache_first() {
    let transport = FakeTransport::answering(AskedQuery::echo);
    let dns = Fixture::new(transport, DnsResolverOptions { max_cache_entries: 4, ..options() });
    for name in ["a.example", "b.example", "c.example", "d.example", "a.example", "e.example"] {
        dns.ask(name).await;
    }

    assert_eq!((dns.client.cached_entry_count(), dns.calls()), (4, 5));
    dns.ask("a.example").await;
    assert_eq!(dns.calls(), 5);
    dns.ask("b.example").await;
    assert_eq!(dns.calls(), 6);
}

#[tokio::test]
async fn the_cache_can_be_turned_off() {
    let transport = FakeTransport::answering(AskedQuery::echo);
    let dns = Fixture::new(transport, DnsResolverOptions { max_cache_entries: 0, ..options() });
    dns.ask("example.com").await;
    dns.ask("example.com").await;
    assert_eq!((dns.calls(), dns.client.cached_entry_count()), (2, 0));
}

#[tokio::test]
async fn the_case_of_a_name_can_be_randomized_and_must_then_come_back() {
    let options = || DnsResolverOptions { randomize_name_case: true, max_cache_entries: 0, ..options() };
    let echoing = Fixture::new(FakeTransport::answering(AskedQuery::echo), options());
    let lowering = Fixture::new(
        FakeTransport::answering(|query| {
            Packet::response(query.id(), &query.name, RecordType::A).address(&query.name, "192.0.2.1").build()
        }),
        options(),
    );
    let mut refused = 0;
    for _ in 0..20 {
        assert!(echoing.ask("mail.example.com").await.is_success());
        refused += usize::from(lowering.query("mail.example.com", RecordType::A).await.is_err());
    }

    let has_upper_case = |query: &AskedQuery| query.bytes[12..].iter().any(u8::is_ascii_uppercase);
    assert!(echoing.transport.queries().iter().any(has_upper_case));
    assert!(refused > 0);
}

#[tokio::test]
async fn each_record_type_is_remembered_on_its_own() {
    let dns = Fixture::answering(AskedQuery::echo);
    dns.ask("Mail.Example.COM.").await;
    dns.ask("mail.example.com").await;
    assert_eq!(dns.calls(), 1);
    dns.query("mail.example.com", RecordType::TXT).await.expect("an answer");
    assert_eq!(dns.calls(), 2);
}

#[test]
fn invalid_options_are_refused() {
    let options = DnsResolverOptions { attempts: 0, ..options() };
    let clock = Arc::new(ManualClock::starting_at(datetime!(2026-01-01 00:00 UTC)));
    assert!(DnsClient::new(FakeTransport::answering(AskedQuery::echo), options, clock).is_err());
}
