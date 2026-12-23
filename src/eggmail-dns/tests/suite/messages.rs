use eggmail_dns::query::build_query;
use eggmail_dns::wire::{FLAG_RECURSION_AVAILABLE, FLAG_RESPONSE, is_response_to};
use eggmail_dns::{
    DnsFailure, DnsMessage, DnsRecord, MxRecord, QueryOptions, RecordData, RecordType, ResponseCode, SoaRecord,
    SrvRecord, TlsaRecord,
};
use eggmail_testkit::Random;

use crate::packets::{Packet, from_hex};

fn parse(packet: &Packet) -> DnsMessage {
    DnsMessage::parse(&packet.build()).expect("a well-formed message")
}

fn only_answer(packet: &Packet) -> DnsRecord {
    let mut answers = parse(packet).answers;
    assert_eq!(answers.len(), 1);
    answers.remove(0)
}

fn is_malformed(packet: &[u8]) -> bool {
    DnsMessage::parse(packet).is_err_and(|error| error.failure == DnsFailure::MalformedResponse)
}

fn response(record_type: RecordType) -> Packet {
    Packet::response(1, "a.example", record_type)
}

#[test]
fn a_hand_assembled_response_is_read() {
    let packet = from_hex(
        "abcd 8180 0001 0001 0000 0000 076578616d706c6503636f6d00 0001 0001 c00c 0001 0001 00000e10 0004 5db8d822",
    );
    let message = DnsMessage::parse(&packet).expect("a well-formed message");
    assert_eq!(message.header.id, 0xABCD);
    assert!(message.header.has(FLAG_RESPONSE) && message.header.has(FLAG_RECURSION_AVAILABLE));
    assert_eq!(message.code(), ResponseCode::NO_ERROR);
    let question = message.question.expect("a question");
    assert_eq!((question.name.as_str(), question.record_type), ("example.com", RecordType::A));
    let expected = DnsRecord {
        name: "example.com".to_owned(),
        ttl: 3600,
        data: RecordData::A("93.184.216.34".parse().expect("an address")),
    };
    assert_eq!(message.answers, [expected]);
}

#[test]
fn a_compressed_mail_exchanger_is_read() {
    let packet = from_hex(
        "0001 8180 0001 0001 0000 0000 076578616d706c6503636f6d00 000f 0001 \
         c00c 000f 0001 0000012c 0009 000a 046d61696c c00c",
    );
    let message = DnsMessage::parse(&packet).expect("a well-formed message");
    let expected = MxRecord { preference: 10, exchange: "mail.example.com".to_owned() };
    assert_eq!(message.answers[0].data, RecordData::Mx(expected));
}

#[test]
fn every_record_type_is_read_with_and_without_compression() {
    let packet = Packet::response(42, "Example.COM", RecordType::ANY)
        .address("example.com", "192.0.2.1")
        .ttl(60)
        .address("example.com", "2001:db8::1")
        .cname("www.example.com", "example.com")
        .ns("example.com", "ns1.example.com")
        .ptr("1.2.0.192.in-addr.arpa", "example.com")
        .mx("example.com", 5, "mx.example.com")
        .srv("_imaps._tcp.example.com", [10, 1, 993], "mx.example.com")
        .txt("example.com", &["v=spf1 ", "include:_spf.example.com ", "-all"])
        .tlsa("_25._tcp.example.com", [3, 1, 1], &[1, 2, 3, 4])
        .raw("example.com", 99, &[9, 8, 7])
        .soa_answer("example.com", 120);
    let text = str::to_owned;
    let expected = [
        ("example.com", 60, RecordData::A("192.0.2.1".parse().expect("an address"))),
        ("example.com", 300, RecordData::Aaaa("2001:db8::1".parse().expect("an address"))),
        ("www.example.com", 300, RecordData::Cname(text("example.com"))),
        ("example.com", 300, RecordData::Ns(text("ns1.example.com"))),
        ("1.2.0.192.in-addr.arpa", 300, RecordData::Ptr(text("example.com"))),
        ("example.com", 300, RecordData::Mx(MxRecord { preference: 5, exchange: text("mx.example.com") })),
        (
            "_imaps._tcp.example.com",
            300,
            RecordData::Srv(SrvRecord { priority: 10, weight: 1, port: 993, target: text("mx.example.com") }),
        ),
        ("example.com", 300, RecordData::Txt(text("v=spf1 include:_spf.example.com -all"))),
        (
            "_25._tcp.example.com",
            300,
            RecordData::Tlsa(TlsaRecord { usage: 3, selector: 1, matching_type: 1, data: vec![1, 2, 3, 4] }),
        ),
        ("example.com", 300, RecordData::Other(RecordType(99), vec![9, 8, 7])),
        (
            "example.com",
            300,
            RecordData::Soa(Box::new(SoaRecord {
                primary_server: text("ns.example"),
                responsible_mailbox: text("hostmaster.example"),
                serial: 2_024_010_101,
                refresh: 7200,
                retry: 900,
                expire: 1_209_600,
                minimum: 120,
            })),
        ),
    ]
    .map(|(name, ttl, data)| DnsRecord { name: name.to_owned(), ttl, data });
    for packet in [packet.clone(), packet.uncompressed()] {
        let message = parse(&packet);
        assert_eq!(message.question.map(|question| question.name).as_deref(), Some("example.com"));
        assert_eq!(message.answers, expected);
    }
}

#[test]
fn the_strings_of_a_text_record_are_joined() {
    let (x, y, z) = ("x".repeat(255), "y".repeat(255), "z".repeat(255));
    let packet = response(RecordType::TXT)
        .txt("a.example", &["hello"])
        .txt("a.example", &["", "a", "", "b"])
        .txt("a.example", &[&x, &y, &z])
        .raw("a.example", 16, &[])
        .raw("a.example", 16, &[1, 0xE9]);
    let message = parse(&packet);
    let texts: Vec<_> = message.answers.iter().filter_map(|record| record.text()).collect();
    assert_eq!(texts, ["hello", "ab", &format!("{x}{y}{z}"), "", "é"]);
}

#[test]
fn the_negative_ttl_is_the_smaller_of_the_two_in_the_soa_record() {
    let missing = parse(&response(RecordType::A).code(ResponseCode::NAME_ERROR).soa("example", 900, 60));
    assert_eq!((missing.code(), missing.negative_ttl()), (ResponseCode::NAME_ERROR, Some(60)));
    assert_eq!(parse(&response(RecordType::A).soa("example", 30, 600)).negative_ttl(), Some(30));
    assert_eq!(parse(&response(RecordType::A)).negative_ttl(), None);
}

#[test]
fn additional_records_are_not_read() {
    let packet = response(RecordType::A).address("a.example", "192.0.2.1").raw("glue.example", 1, &[1, 2, 3]);
    let message = parse(&packet.in_additional_section());
    assert_eq!((message.answers.len(), message.header.additional_count), (1, 1));
}

#[test]
fn records_of_another_class_are_skipped() {
    let packet = response(RecordType::A).raw("a.example", 1, &[1, 2, 3, 4]).class(3).address("a.example", "192.0.2.9");
    assert_eq!(only_answer(&packet).data, RecordData::A("192.0.2.9".parse().expect("an address")));
}

#[test]
fn a_ttl_with_the_highest_bit_set_counts_as_zero() {
    let packet = response(RecordType::A).address("a.example", "192.0.2.1").ttl(0x8000_0001);
    assert_eq!(only_answer(&packet).ttl, 0);
}

#[test]
fn flags_and_codes_are_read() {
    let message = parse(&response(RecordType::A).truncated().authentic());
    assert!(message.is_truncated() && message.has_authentic_data());
    assert_eq!(parse(&response(RecordType::A).code(ResponseCode::REFUSED)).code(), ResponseCode::REFUSED);
}

#[test]
fn names_are_lower_cased_and_odd_bytes_are_escaped() {
    let packet = response(RecordType::A).raw("MiXeD.Example", 5, b"\x03a.b\x01\\\x02\x20\xFF\x00");
    let cname = only_answer(&packet);
    assert_eq!(cname.name, "mixed.example");
    assert_eq!(cname.canonical_name(), Some("a\\.b.\\\\.\\032\\255"));
}

#[test]
fn record_data_of_the_wrong_length_is_malformed() {
    let cases: [(u16, &[u8]); 9] = [
        (1, &[1, 2, 3]),
        (1, &[1, 2, 3, 4, 5]),
        (28, &[0; 15]),
        (15, &[0, 1]),
        (52, &[1, 2]),
        (5, &[0, 0]),
        (5, &[]),
        (6, &[0, 0, 1, 2, 3]),
        (16, b"\x05ab"),
    ];
    for (record_type, data) in cases {
        let packet = response(RecordType::A).raw("a.example", record_type, data).build();
        assert!(is_malformed(&packet), "{record_type}: {data:?}");
    }
}

#[test]
fn hostile_names_are_malformed() {
    let header = "0001 8180 0001 0000 0000 0000";
    let cases = [
        (
            "a name that runs past its record",
            "0001 8180 0001 0001 0000 0000 016100 0005 0001 c00c 0005 0001 0000003c 0001 056161616161 00".to_owned(),
        ),
        ("a pointer to itself", format!("{header} c00c 0001 0001")),
        (
            "a pointer to a later name",
            "0001 8180 0000 0001 0000 0000 c01a 0001 0001 00000000 0004 01020304 0161 00".to_owned(),
        ),
        ("two pointers at each other", format!("{header} c00e c00c 0001 0001")),
        ("a reserved label type", format!("{header} 4001 0001 0001")),
        ("a name of 257 bytes", format!("{header} {} 00 0001 0001", format!("3f{}", "61".repeat(63)).repeat(4))),
        ("a lying record count", "0001 8180 0000 ffff 0000 0000".to_owned()),
        ("two questions", "0001 8180 0002 0000 0000 0000".to_owned()),
        ("a question of another class", format!("{header} 0161 00 0001 0003")),
    ];
    for (problem, packet) in cases {
        assert!(is_malformed(&from_hex(&packet)), "{problem}");
    }
}

fn pointer_chain(pointers: usize) -> Vec<u8> {
    let pointer = |target: usize| (0xC000 | u16::try_from(target).expect("a small offset")).to_be_bytes();
    let mut packet = from_hex("0001 8180 0001 0002 0000 0000 0161 00 0001 0001 c00c 0063 0001 00000000");
    packet.extend(u16::try_from(pointers * 2).expect("a small length").to_be_bytes());
    let start = packet.len();
    let targets = std::iter::once(12).chain((0..pointers).map(|index| start + 2 * index));
    packet.extend(targets.flat_map(pointer));
    packet.extend(from_hex("0001 0001 00000000 0004 01020304"));
    packet
}

#[test]
fn chains_of_pointers_are_followed_up_to_a_limit() {
    let message = DnsMessage::parse(&pointer_chain(100)).expect("a well-formed message");
    assert_eq!(message.answers[1].name, "a");
    assert!(is_malformed(&pointer_chain(200)));
}

#[test]
fn a_name_of_255_bytes_is_accepted() {
    let label = |length: usize| format!("{length:02x}{}", "61".repeat(length));
    let name = format!("{}{}{}{}00", label(63), label(63), label(63), label(61));
    let message = DnsMessage::parse(&from_hex(&format!("0001 8180 0001 0000 0000 0000 {name} 0001 0001")));
    let question = message.expect("a well-formed message").question.expect("a question");
    assert_eq!(question.name.len(), 253);
}

fn samples() -> [Vec<u8>; 6] {
    [
        Packet::response(1, "example.com", RecordType::A)
            .address("example.com", "192.0.2.1")
            .address("example.com", "2001:db8::2"),
        Packet::response(2, "example.com", RecordType::MX).mx("example.com", 10, "mail.example.com").mx(
            "example.com",
            20,
            "mail2.example.com",
        ),
        Packet::response(3, "example.com", RecordType::TXT).txt("example.com", &["v=spf1", " -all"]).soa(
            "example.com",
            100,
            50,
        ),
        Packet::response(4, "www.example.com", RecordType::A)
            .cname("www.example.com", "edge.cdn.example.net")
            .address("edge.cdn.example.net", "198.51.100.7"),
        Packet::response(5, "x.example.com", RecordType::A).code(ResponseCode::NAME_ERROR).soa("example.com", 100, 50),
        Packet::response(6, "_25._tcp.mx.example.com", RecordType::TLSA).tlsa(
            "_25._tcp.mx.example.com",
            [3, 1, 1],
            &[0; 32],
        ),
    ]
    .map(|packet| packet.build())
}

#[test]
fn no_prefix_of_a_message_is_a_message() {
    for packet in samples() {
        assert!(DnsMessage::parse(&packet).is_ok());
        for length in 0..packet.len() {
            assert!(is_malformed(&packet[..length]), "{length} of {}", packet.len());
        }
    }
}

#[test]
fn damaged_and_random_messages_are_handled() {
    let mut random = Random::new(20_260_101);
    for packet in samples() {
        for _ in 0..4000 {
            let mut damaged = packet.clone();
            for _ in 0..random.in_range(1..6) {
                let at = random.below(damaged.len());
                damaged[at] = random.byte();
            }

            let _ = DnsMessage::parse(&damaged);
        }
    }

    for round in 0..20_000 {
        let length = random.below(700);
        let mut packet = random.bytes(length);
        if length >= 12 && round % 2 == 0 {
            packet[2] |= 0x80;
            packet[4..8].copy_from_slice(&[0, u8::from(round % 3 == 0), 0, random.byte() % 4]);
        }

        let _ = DnsMessage::parse(&packet);
    }
}

#[test]
fn a_response_belongs_to_a_query_only_when_id_question_and_flags_match() {
    let query = build_query(0x1234, "ExAmPlE.com", RecordType::A, &QueryOptions::default()).expect("a query");
    let echo = Packet::reply_to(&query).address("example.com", "192.0.2.1").build();
    assert!(is_response_to(&query, &echo, true) && is_response_to(&query, &echo, false));
    let lowered = Packet::response(0x1234, "example.com", RecordType::A).build();
    assert!(is_response_to(&query, &lowered, false) && !is_response_to(&query, &lowered, true));

    let mut not_a_response = Packet::reply_to(&query);
    not_a_response.flags = 0x0100;
    let others = [
        ("id", Packet::response(0x1235, "ExAmPlE.com", RecordType::A).build()),
        ("name", Packet::response(0x1234, "ExAmPlE.org", RecordType::A).build()),
        ("type", Packet::response(0x1234, "ExAmPlE.com", RecordType::MX).build()),
        ("no question", Packet::reply_to(&query).without_question().build()),
        ("a query", not_a_response.build()),
        ("cut off", echo[..20].to_vec()),
        ("empty", Vec::new()),
    ];
    for (difference, response) in others {
        assert!(!is_response_to(&query, &response, false), "{difference}");
    }

    assert!(!is_response_to(&[], &echo, false));
}
