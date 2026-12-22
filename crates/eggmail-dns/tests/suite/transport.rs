use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr, UdpSocket as StdUdpSocket};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use eggmail_core::SystemClock;
use eggmail_core::futures::join_all;
use eggmail_dns::query::build_query;
use eggmail_dns::{
    DnsClient, DnsError, DnsFailure, DnsMessage, DnsResolver as _, DnsResolverOptions, DnsTransport as _,
    QueryOptions, RecordType, ResponseCode, UdpTcpTransport,
};
use tokio::time::timeout;

use crate::packets::Packet;
use crate::servers::{LoopbackServer, Received};

fn options(servers: &[SocketAddr]) -> DnsResolverOptions {
    DnsResolverOptions {
        servers: servers.to_vec(),
        attempt_timeout: Duration::from_millis(250),
        max_attempt_timeout: Duration::from_millis(500),
        backoff_multiplier: 1.5,
        attempts: 2,
        ..DnsResolverOptions::default()
    }
}

fn once(servers: &[SocketAddr]) -> DnsResolverOptions {
    DnsResolverOptions { attempts: 1, ..options(servers) }
}

fn patient(servers: &[SocketAddr]) -> DnsResolverOptions {
    let limit = Duration::from_secs(5);
    DnsResolverOptions { attempt_timeout: limit, max_attempt_timeout: limit, ..options(servers) }
}

fn query_with_id(id: u16) -> Vec<u8> {
    build_query(id, "example.com", RecordType::A, &QueryOptions::default()).expect("a query")
}

async fn exchange(options: DnsResolverOptions) -> Result<DnsMessage, DnsError> {
    let transport = UdpTcpTransport::new(options).expect("valid options");
    transport.exchange(&query_with_id(4711)).await.map(|response| parse(&response))
}

fn parse(response: &[u8]) -> DnsMessage {
    DnsMessage::parse(response).expect("a well-formed message")
}

fn address_in(message: &DnsMessage) -> Option<String> {
    message.answers.first()?.address().map(|address| address.to_string())
}

fn failure(result: Result<DnsMessage, DnsError>) -> DnsFailure {
    result.expect_err("a failed exchange").failure
}

fn answer(received: &Received, address: &str) -> Vec<Vec<u8>> {
    vec![received.query.reply().address("example.com", address).build()]
}

fn truncated(received: &Received) -> Vec<Vec<u8>> {
    vec![received.query.reply().truncated().build()]
}

#[tokio::test]
async fn a_query_is_answered_over_udp() {
    let server = LoopbackServer::start(|received| answer(received, "192.0.2.1")).await;
    let message = exchange(options(&[server.address])).await.expect("an answer");
    assert_eq!(address_in(&message).as_deref(), Some("192.0.2.1"));
    assert_eq!((server.udp_queries(), server.tcp_queries()), (1, 0));
}

#[tokio::test]
async fn a_truncated_answer_is_asked_for_again_over_tcp() {
    let server = LoopbackServer::start(|received| {
        if !received.is_tcp {
            return truncated(received);
        }

        let text = "a".repeat(120);
        let reply = (0..400).fold(received.query.reply(), |reply, _| reply.txt("example.com", &[&text]));
        vec![reply.build()]
    })
    .await;
    let message = exchange(patient(&[server.address])).await.expect("an answer");
    assert!(!message.is_truncated());
    assert_eq!(message.answers.len(), 400);
    assert_eq!((server.udp_queries(), server.tcp_queries()), (1, 1));
}

#[tokio::test]
async fn a_truncated_answer_is_an_error_without_tcp() {
    let server = LoopbackServer::start(truncated).await;
    let without_tcp = DnsResolverOptions { enable_tcp_fallback: false, ..options(&[server.address]) };
    assert_eq!(failure(exchange(without_tcp).await), DnsFailure::ResponseMismatch);
    assert_eq!(server.tcp_queries(), 0);
}

#[tokio::test]
async fn a_lost_datagram_is_sent_again() {
    let server = LoopbackServer::start(|received| {
        if received.sequence == 1 { Vec::new() } else { answer(received, "192.0.2.1") }
    })
    .await;
    let message = exchange(options(&[server.address])).await.expect("an answer");
    assert_eq!(address_in(&message).as_deref(), Some("192.0.2.1"));
    assert_eq!(server.udp_queries(), 2);
}

#[tokio::test]
async fn a_silent_server_is_passed_over_and_the_working_one_is_remembered() {
    let silent = LoopbackServer::silent().await;
    let working = LoopbackServer::start(|received| answer(received, "192.0.2.77")).await;
    let transport = UdpTcpTransport::new(options(&[silent.address, working.address])).expect("valid options");
    for asked in 1..=2 {
        let response = transport.exchange(&query_with_id(asked)).await.expect("an answer");
        assert_eq!(address_in(&parse(&response)).as_deref(), Some("192.0.2.77"));
        assert_eq!((silent.udp_queries(), working.udp_queries()), (1, usize::from(asked)));
    }
}

#[tokio::test]
async fn a_closed_port_is_passed_over() {
    let closed = StdUdpSocket::bind("127.0.0.1:0").and_then(|socket| socket.local_addr()).expect("a port");
    let working = LoopbackServer::start(|received| answer(received, "192.0.2.1")).await;
    let message = exchange(options(&[closed, working.address])).await.expect("an answer");
    assert_eq!(address_in(&message).as_deref(), Some("192.0.2.1"));
}

#[tokio::test]
async fn silence_from_every_server_is_a_timeout_after_all_attempts() {
    let (a, b) = (LoopbackServer::silent().await, LoopbackServer::silent().await);
    assert_eq!(failure(exchange(options(&[a.address, b.address])).await), DnsFailure::Timeout);
    assert_eq!((a.udp_queries(), b.udp_queries()), (2, 2));
}

#[tokio::test]
async fn forged_datagrams_are_ignored() {
    let server = LoopbackServer::start(|received| {
        let reply = received.query.reply();
        let from_another_port = reply.clone().address("example.com", "203.0.113.3").build();
        let other_port = StdUdpSocket::bind("127.0.0.1:0").expect("a port");
        other_port.send_to(&from_another_port, received.from).expect("a sent datagram");
        let mut wrong_id = reply.clone().address("example.com", "203.0.113.1");
        wrong_id.id ^= 0x5555;
        let wrong_question = Packet::response(received.query.id(), "evil.example", RecordType::A)
            .address("evil.example", "203.0.113.2")
            .build();
        let genuine = reply.address("example.com", "192.0.2.1").build();
        vec![vec![0, 1, 2], wrong_id.build(), wrong_question, genuine]
    })
    .await;
    let message = exchange(options(&[server.address])).await.expect("an answer");
    assert_eq!(address_in(&message).as_deref(), Some("192.0.2.1"));
}

fn with_wrong_id(received: &Received) -> Vec<Vec<u8>> {
    let mut forged = received.query.reply().address("example.com", "203.0.113.1");
    forged.id ^= 1;
    vec![forged.build()]
}

#[tokio::test]
async fn only_forged_datagrams_are_a_timeout() {
    let server = LoopbackServer::start(with_wrong_id).await;
    assert_eq!(failure(exchange(once(&[server.address])).await), DnsFailure::Timeout);
}

#[tokio::test]
async fn a_forged_tcp_answer_is_refused() {
    let server = LoopbackServer::start(|received| {
        if received.is_tcp { with_wrong_id(received) } else { truncated(received) }
    })
    .await;
    assert_eq!(failure(exchange(once(&[server.address])).await), DnsFailure::ResponseMismatch);
}

#[tokio::test]
async fn a_tcp_connection_closed_without_an_answer_is_a_network_failure() {
    let server =
        LoopbackServer::start(|received| if received.is_tcp { Vec::new() } else { truncated(received) }).await;
    assert_eq!(failure(exchange(once(&[server.address])).await), DnsFailure::Network);
}

#[tokio::test]
async fn a_failing_server_is_not_asked_twice() {
    let failing = LoopbackServer::start(|received| {
        vec![received.query.reply().code(ResponseCode::SERVER_FAILURE).build()]
    })
    .await;
    let refusing =
        LoopbackServer::start(|received| vec![received.query.reply().code(ResponseCode::REFUSED).build()]).await;
    let message = exchange(options(&[failing.address, refusing.address])).await.expect("an answer");
    assert_eq!(message.code(), ResponseCode::REFUSED);
    assert_eq!((failing.udp_queries(), refusing.udp_queries()), (1, 1));

    let working = LoopbackServer::start(|received| answer(received, "192.0.2.5")).await;
    let message = exchange(options(&[failing.address, working.address])).await.expect("an answer");
    assert_eq!(address_in(&message).as_deref(), Some("192.0.2.5"));
    assert_eq!(failing.udp_queries(), 2);
}

#[tokio::test]
async fn a_missing_name_is_a_final_answer() {
    let first =
        LoopbackServer::start(|received| vec![received.query.reply().code(ResponseCode::NAME_ERROR).build()]).await;
    let second = LoopbackServer::start(|received| answer(received, "192.0.2.1")).await;
    let message = exchange(options(&[first.address, second.address])).await.expect("an answer");
    assert_eq!(message.code(), ResponseCode::NAME_ERROR);
    assert_eq!(second.udp_queries(), 0);
}

#[tokio::test]
async fn a_dropped_exchange_stops_at_once() {
    let server = LoopbackServer::silent().await;
    let transport = UdpTcpTransport::new(patient(&[server.address])).expect("valid options");
    let query = query_with_id(1);
    assert!(timeout(Duration::from_millis(100), transport.exchange(&query)).await.is_err());
}

#[tokio::test]
async fn every_query_uses_its_own_source_port() {
    let ports = Arc::new(Mutex::new(HashSet::new()));
    let seen = Arc::clone(&ports);
    let server = LoopbackServer::start(move |received| {
        seen.lock().expect("an unpoisoned lock").insert(received.from.port());
        answer(received, "192.0.2.1")
    })
    .await;
    let transport = UdpTcpTransport::new(patient(&[server.address])).expect("valid options");
    for id in 0..20 {
        transport.exchange(&query_with_id(id)).await.expect("an answer");
    }

    let distinct = ports.lock().expect("an unpoisoned lock").len();
    assert!(distinct >= 15, "only {distinct} source ports in 20 queries");
}

#[tokio::test]
async fn a_randomized_name_must_come_back_in_the_same_case() {
    let lowering = LoopbackServer::start(|received| {
        let reply = Packet::response(received.query.id(), "example.com", RecordType::A);
        vec![reply.address("example.com", "192.0.2.1").build()]
    })
    .await;
    let echoing = LoopbackServer::start(|received| answer(received, "192.0.2.1")).await;
    let query = build_query(77, "ExAmPlE.CoM", RecordType::A, &QueryOptions::default()).expect("a query");
    for (server, randomize_name_case, is_accepted) in
        [(&lowering, true, false), (&lowering, false, true), (&echoing, true, true)]
    {
        let options = DnsResolverOptions { randomize_name_case, ..once(&[server.address]) };
        let transport = UdpTcpTransport::new(options).expect("valid options");
        assert_eq!(transport.exchange(&query).await.is_ok(), is_accepted);
    }
}

#[tokio::test]
async fn a_server_may_have_an_ipv6_address() {
    if let Ok(server) = LoopbackServer::start_on("::1", |received| answer(received, "192.0.2.1")).await {
        let message = exchange(options(&[server.address])).await.expect("an answer");
        assert_eq!(address_in(&message).as_deref(), Some("192.0.2.1"));
    }
}

#[tokio::test]
async fn concurrent_exchanges_get_their_own_answers() {
    let address_for = |id: u16| format!("10.0.{}.{}", id >> 8, id & 0xFF);
    let server = LoopbackServer::start(move |received| answer(received, &address_for(received.query.id()))).await;
    let transport = UdpTcpTransport::new(patient(&[server.address])).expect("valid options");
    let queries: Vec<(u16, Vec<u8>)> = (1..=100).map(|i| (i * 300, query_with_id(i * 300))).collect();
    let responses = join_all(queries.iter().map(|(_, query)| transport.exchange(query))).await;
    for ((id, _), response) in queries.iter().zip(responses) {
        let message = parse(&response.expect("an answer"));
        assert_eq!(address_in(&message), Some(address_for(*id)));
    }
}

#[tokio::test]
async fn a_malformed_query_is_never_sent() {
    let server = LoopbackServer::silent().await;
    let transport = UdpTcpTransport::new(options(&[server.address])).expect("valid options");
    let error = transport.exchange(&[1, 2, 3]).await.expect_err("a refused query");
    assert_eq!((error.failure, server.udp_queries()), (DnsFailure::InvalidRequest, 0));
}

#[tokio::test]
async fn the_whole_client_resolves_a_cname_over_the_network() {
    let server = LoopbackServer::start(|received| {
        let reply = received.query.reply().cname("www.example.com", "edge.example.net");
        vec![reply.address("edge.example.net", "198.51.100.9").build()]
    })
    .await;
    let client =
        DnsClient::over_network(options(&[server.address]), Arc::new(SystemClock)).expect("valid options");
    let response = client.query("WWW.Example.com", RecordType::A).await.expect("an answer");
    let addresses: Vec<IpAddr> = response.answers.iter().filter_map(|record| record.address()).collect();
    assert_eq!(addresses, ["198.51.100.9".parse::<IpAddr>().expect("an address")]);
    assert!(response.is_success() && !response.authenticated);
}
