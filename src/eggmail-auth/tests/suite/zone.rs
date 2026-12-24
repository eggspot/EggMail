use std::sync::Arc;

use eggmail_dns::{RecordData, RecordType, ResponseCode};
use eggmail_testkit::StaticDns;

pub(crate) fn zone(lines: &[&str]) -> Arc<StaticDns> {
    let dns = StaticDns::default();
    for line in lines {
        add_line(&dns, line);
    }

    Arc::new(dns)
}

pub(crate) fn add_line(dns: &StaticDns, line: &str) {
    let (name, rest) = line.split_once(' ').unwrap_or((line, "EXISTS"));
    let (kind, value) = rest.split_once(' ').unwrap_or((rest, ""));
    match kind {
        "TXT" => dns.txt(name, value),
        "A" | "AAAA" => dns.address(name, value),
        "CNAME" => dns.cname(name, value),
        "MX" => {
            let (preference, exchange) = value.split_once(' ').expect("a preference and an exchange");
            dns.mx(name, preference.parse().expect("a preference"), exchange)
        }
        "PTR" => dns.add(name, RecordData::Ptr(value.to_ascii_lowercase())),
        "EXISTS" => dns.ns(name, "ns.example.com"),
        "SERVFAIL" => dns.fail_with(name, record_type(value), ResponseCode::SERVER_FAILURE),
        "REFUSED" => dns.fail_with(name, record_type(value), ResponseCode::REFUSED),
        _ => panic!("unknown record type in {line:?}"),
    };
}

fn record_type(name: &str) -> RecordType {
    match name {
        "TXT" => RecordType::TXT,
        "A" => RecordType::A,
        "AAAA" => RecordType::AAAA,
        "MX" => RecordType::MX,
        "PTR" => RecordType::PTR,
        _ => panic!("unknown record type {name:?}"),
    }
}
