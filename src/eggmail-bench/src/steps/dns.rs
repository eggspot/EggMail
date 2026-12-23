use std::net::IpAddr;

use eggmail_dns::query::build_query;
use eggmail_dns::wire::{HEADER_LENGTH, is_response_to, question};
use eggmail_dns::{DnsMessage, QueryOptions, RecordType, names};

use crate::Result;
use crate::measure::Bench;

const ID: u16 = 0x1234;
const POINTER_TO_THE_QUESTION: [u8; 2] = [0xC0, HEADER_LENGTH as u8];
const CLASS_AND_TTL: [u8; 6] = [0, 1, 0, 0, 1, 0x2C];

fn record(record_type: RecordType, data: &[u8]) -> Vec<u8> {
    let length = u16::try_from(data.len()).expect("short record data").to_be_bytes();
    [&POINTER_TO_THE_QUESTION, record_type.0.to_be_bytes().as_slice(), &CLASS_AND_TTL, &length, data].concat()
}

fn exchanger(preference: u16, host: &str) -> Vec<u8> {
    let name = [&[host.len() as u8], host.as_bytes(), &POINTER_TO_THE_QUESTION].concat();
    record(RecordType::MX, &[preference.to_be_bytes().as_slice(), &name].concat())
}

fn text(parts: &[&str]) -> Vec<u8> {
    let strings: Vec<Vec<u8>> = parts.iter().map(|part| [&[part.len() as u8], part.as_bytes()].concat()).collect();
    record(RecordType::TXT, &strings.concat())
}

fn response_to(query: &[u8], answers: &[Vec<u8>]) -> Vec<u8> {
    let answer_count = u8::try_from(answers.len()).expect("few answers");
    let header = [query[0], query[1], 0x81, 0x80, 0, 1, 0, answer_count, 0, 0, 0, 0];
    let question = question(query).expect("the query has a question");
    [header.as_slice(), question, &answers.concat()].concat()
}

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    let options = QueryOptions { dnssec_ok: true, ..QueryOptions::default() };
    let query = build_query(ID, "example.com", RecordType::MX, &options)?;
    let exchangers = [exchanger(10, "mx1"), exchanger(20, "mx2"), exchanger(30, "mx3"), exchanger(40, "mx4")];
    let mx_response = response_to(&query, &exchangers);
    let texts = text(&["v=spf1 include:_spf.example.com ip4:192.0.2.0/24 ", "ip6:2001:db8::/32 -all"]);
    let txt_response = response_to(&build_query(ID, "example.com", RecordType::TXT, &options)?, &[texts]);
    assert_eq!(DnsMessage::parse(&mx_response)?.answers.len(), exchangers.len());
    assert_eq!(DnsMessage::parse(&txt_response)?.answers.len(), 1);
    assert!(is_response_to(&query, &mx_response, false));
    let address: IpAddr = "2001:db8::1234".parse()?;

    bench
        .measure("dns: build a query", async || {
            build_query(ID, "mail.example.com", RecordType::MX, &options).expect("a query")
        })
        .await;
    bench
        .measure("dns: match an answer to its query", async || {
            is_response_to(&query, &mx_response, false)
        })
        .await;
    bench.measure("dns: parse four MX records", async || DnsMessage::parse(&mx_response)).await;
    bench.measure("dns: parse a TXT record", async || DnsMessage::parse(&txt_response)).await;
    bench.measure("dns: reverse name", async || names::reverse_lookup_name(address)).await;
    bench.measure("dns: normalize a normal name", async || names::normalize("mail.example.com")).await;
    Ok(())
}
