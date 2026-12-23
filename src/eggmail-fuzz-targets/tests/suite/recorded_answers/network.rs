use eggmail_core::hex;
use eggmail_dns::query::build_query;
use eggmail_dns::wire::{FLAG_AUTHENTIC_DATA, FLAG_TRUNCATED};
use eggmail_dns::{DnsMessage, DnsRecord, QueryOptions, RecordData, RecordType, names};
use eggmail_fuzz_targets::{latin1, utf8_or_latin1};
use eggmail_tls::MtaStsPolicy;
use eggmail_tls::mta_sts::parse_id;
use eggmail_tls::reporting::{ReportEndpoint, parse_endpoint, parse_endpoints};
use serde_json::{Value, json};

use super::name_of;

const QUERY_ID: u16 = 0x1234;
const LONGEST_NAME_TEXT: usize = 600;

pub(crate) fn dns_message(input: &[u8]) -> Value {
    let text = latin1(&input[..input.len().min(LONGEST_NAME_TEXT)]);
    let query = build_query(QUERY_ID, &text, RecordType::TXT, &QueryOptions::default());
    json!({
        "message": DnsMessage::parse(input).ok().as_ref().map(message),
        "normalizedName": names::normalize(&text),
        "query": query.ok().as_deref().map(hex::encode),
    })
}

fn message(message: &DnsMessage) -> Value {
    let question = message
        .question
        .as_ref()
        .map(|question| json!({ "name": question.name, "type": question.record_type.0 }));
    json!({
        "id": message.header.id,
        "code": message.header.code().0,
        "isTruncated": message.header.has(FLAG_TRUNCATED),
        "hasAuthenticData": message.header.has(FLAG_AUTHENTIC_DATA),
        "question": question,
        "answers": message.answers.iter().map(record).collect::<Vec<_>>(),
        "authority": message.authority.iter().map(record).collect::<Vec<_>>(),
        "negativeTtl": message.negative_ttl(),
    })
}

fn record(record: &DnsRecord) -> Value {
    json!({
        "name": record.name,
        "type": record.data.record_type().0,
        "ttl": record.ttl,
        "data": data_of(record),
    })
}

fn data_of(record: &DnsRecord) -> String {
    match &record.data {
        RecordData::A(address) => address.to_string(),
        RecordData::Aaaa(address) => address.to_string(),
        RecordData::Cname(name) | RecordData::Ns(name) | RecordData::Ptr(name) => name.clone(),
        RecordData::Mx(mx) => format!("{} {}", mx.preference, mx.exchange),
        RecordData::Srv(service) => {
            format!("{} {} {} {}", service.priority, service.weight, service.port, service.target)
        }
        RecordData::Txt(text) => text.clone(),
        RecordData::Soa(soa) => format!(
            "{} {} {} {} {} {} {}",
            soa.primary_server,
            soa.responsible_mailbox,
            soa.serial,
            soa.refresh,
            soa.retry,
            soa.expire,
            soa.minimum
        ),
        RecordData::Tlsa(tlsa) => {
            format!("{} {} {} {}", tlsa.usage, tlsa.selector, tlsa.matching_type, hex::encode(&tlsa.data))
        }
        RecordData::Other(_, data) => hex::encode(data),
    }
}

pub(crate) fn mta_sts(input: &[u8]) -> Value {
    let policy = MtaStsPolicy::parse(input).ok().map(|policy| {
        json!({
            "mode": name_of(policy.mode),
            "mxPatterns": policy.mx_patterns.iter().map(|pattern| pattern.as_str()).collect::<Vec<_>>(),
            "maxAge": policy.max_age.as_secs(),
            "allowsAnMx": policy.allows("mx1.example.com"),
        })
    });
    json!({ "policy": policy, "id": parse_id(&String::from_utf8_lossy(input)) })
}

pub(crate) fn tls_reporting(input: &[u8]) -> Value {
    let text = utf8_or_latin1(input);
    json!({
        "endpoints": parse_endpoints(&text).map(|endpoints| endpoints.iter().map(endpoint).collect::<Vec<_>>()),
        "endpoint": parse_endpoint(&text).as_ref().map(endpoint),
    })
}

fn endpoint(endpoint: &ReportEndpoint) -> String {
    match endpoint {
        ReportEndpoint::Mailbox(address) => format!("mailto:{address}"),
        ReportEndpoint::Https(url) => url.to_string(),
    }
}
