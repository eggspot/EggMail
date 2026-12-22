use eggmail_dns::query::{MAX_QUERY_LENGTH, build_query};
use eggmail_dns::wire::{FLAG_AUTHENTIC_DATA, FLAG_CHECKING_DISABLED, FLAG_RECURSION_DESIRED, FLAG_RESPONSE, Header};
use eggmail_dns::{DnsFailure, QueryOptions, RecordType};

use crate::packets::from_hex;

const WITHOUT_EDNS: QueryOptions = QueryOptions {
    edns_udp_payload_size: None,
    dnssec_ok: false,
    authentic_data: false,
    checking_disabled: false,
};

fn plain_query(id: u16, name: &str, record_type: RecordType) -> Vec<u8> {
    build_query(id, name, record_type, &WITHOUT_EDNS).expect("a query")
}

#[test]
fn a_plain_query_has_the_layout_of_rfc_1035() {
    let query = plain_query(0xABCD, "example.com", RecordType::A);
    assert_eq!(query, from_hex("abcd 0100 0001 0000 0000 0000 076578616d706c6503636f6d00 0001 0001"));
}

#[test]
fn an_edns_query_announces_its_payload_size() {
    let query = build_query(1, "example.com", RecordType::MX, &QueryOptions::default()).expect("a query");
    let expected = "0001 0100 0001 0000 0000 0001 076578616d706c6503636f6d00 000f 0001 00 0029 04d0 00000000 0000";
    assert_eq!(query, from_hex(expected));
}

#[test]
fn dnssec_options_are_written_as_flags() {
    let options = QueryOptions {
        edns_udp_payload_size: Some(4096),
        dnssec_ok: true,
        authentic_data: true,
        checking_disabled: true,
    };
    let query = build_query(1, "a.b", RecordType::TLSA, &options).expect("a query");
    let header = Header::read(&query).expect("a header");
    for flag in [FLAG_RECURSION_DESIRED, FLAG_AUTHENTIC_DATA, FLAG_CHECKING_DISABLED] {
        assert!(header.has(flag), "{flag:#x}");
    }

    assert!(!header.has(FLAG_RESPONSE));
    assert_eq!(header.additional_count, 1);
    assert_eq!(query[query.len() - 11..], from_hex("00 0029 1000 00 00 8000 0000"));
}

#[test]
fn a_payload_size_below_512_is_raised() {
    let options = QueryOptions { edns_udp_payload_size: Some(100), ..QueryOptions::default() };
    let query = build_query(1, "a.b", RecordType::A, &options).expect("a query");
    assert_eq!(query[query.len() - 10..query.len() - 6], from_hex("0029 0200"));
}

#[test]
fn a_trailing_dot_is_ignored_and_the_root_is_one_zero_byte() {
    assert_eq!(plain_query(7, "example.com.", RecordType::A), plain_query(7, "example.com", RecordType::A));
    assert_eq!(plain_query(7, "", RecordType::NS).len(), 12 + 1 + 4);
}

#[test]
fn the_case_of_a_name_is_kept() {
    let query = plain_query(1, "ExAmPlE.CoM", RecordType::A);
    assert!(query.windows(7).any(|bytes| bytes == b"ExAmPlE"));
}

#[test]
fn names_that_cannot_be_written_are_refused() {
    let (label, name) = ("a".repeat(63), format!("{0}.{0}.{0}.{1}", "a".repeat(63), "d".repeat(61)));
    assert_eq!(name.len(), 253);
    assert!(plain_query(1, &format!("{label}.example"), RecordType::A).len() <= MAX_QUERY_LENGTH);
    let longest = build_query(1, &name, RecordType::A, &QueryOptions::default()).expect("a query");
    assert_eq!(longest.len(), MAX_QUERY_LENGTH);
    let (long_label, long_name) = (format!("{label}a.example"), format!("{name}a"));
    for name in ["a..b", "..", "a b.example", "a\\b", "é.example", &long_label, &long_name] {
        let error = build_query(1, name, RecordType::A, &QueryOptions::default()).expect_err("a bad name");
        assert_eq!(error.failure, DnsFailure::InvalidRequest, "{name}");
    }
}
