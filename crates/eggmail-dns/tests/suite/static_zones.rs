use std::net::IpAddr;

use eggmail_dns::lookups;
use eggmail_dns::{DnsResolver as _, RecordType, ResponseCode, TlsaRecord};
use eggmail_testkit::StaticDns;

fn ip(text: &str) -> IpAddr {
    text.parse().expect("an IP address")
}

#[tokio::test]
async fn queries_are_counted_per_question() {
    let dns = StaticDns::default();
    dns.address("a.example", "192.0.2.1");
    for (name, record_type) in
        [("A.example.", RecordType::A), ("a.example", RecordType::A), ("a.example", RecordType::TXT)]
    {
        dns.query(name, record_type).await.expect("an answer");
    }

    assert_eq!(dns.query_count(), 3);
    assert_eq!(dns.query_count_of("a.example", RecordType::A), 2);
    assert_eq!(dns.query_count_of("b.example", RecordType::A), 0);
}

#[tokio::test]
async fn lookups_return_plain_values() {
    let dns = StaticDns::default();
    dns.ptr("192.0.2.9", "mail.example.com")
        .ptr("2001:db8::9", "mail6.example.com")
        .tlsa("mail.example.com", 25, [3, 1, 1], &[1, 2, 3])
        .cname("www.example.com", "example.com")
        .address("example.com", "192.0.2.1")
        .address("example.com", "2001:db8::1")
        .txt("example.com", "v=spf1 -all")
        .txt("example.com", "other")
        .mx("example.com", 20, "b.example.com")
        .mx("example.com", 10, "a.example.com");
    assert_eq!(lookups::host_names(&dns, ip("192.0.2.9")).await.as_deref(), Ok(&["mail.example.com".to_owned()][..]));
    assert_eq!(
        lookups::host_names(&dns, ip("2001:db8::9")).await.as_deref(),
        Ok(&["mail6.example.com".to_owned()][..])
    );
    let tlsa = TlsaRecord { usage: 3, selector: 1, matching_type: 1, data: vec![1, 2, 3] };
    assert_eq!(lookups::tlsa_records(&dns, "Mail.Example.com", 25).await, Ok(vec![tlsa]));
    assert_eq!(
        lookups::addresses(&dns, "www.example.com").await,
        Ok(vec![ip("192.0.2.1"), ip("2001:db8::1")])
    );
    assert_eq!(
        lookups::texts(&dns, "example.com").await,
        Ok(vec!["v=spf1 -all".to_owned(), "other".to_owned()])
    );
    assert_eq!(lookups::texts(&dns, "missing.example").await, Ok(Vec::new()));
    let exchangers = lookups::mail_exchangers(&dns, "example.com").await.expect("an answer");
    let hosts: Vec<&str> = exchangers.iter().map(|record| record.exchange.as_str()).collect();
    assert_eq!(hosts, ["a.example.com", "b.example.com"]);
}

#[tokio::test]
async fn a_cname_loop_ends() {
    let dns = StaticDns::default();
    dns.cname("a.example", "b.example").cname("b.example", "a.example");
    let response = dns.query("a.example", RecordType::A).await.expect("an answer");
    assert_eq!(response.code, ResponseCode::SERVER_FAILURE);
}
