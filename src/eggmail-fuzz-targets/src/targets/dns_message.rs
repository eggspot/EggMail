use eggmail_dns::query::{MAX_QUERY_LENGTH, build_query};
use eggmail_dns::{DnsFailure, DnsMessage, QueryOptions, RecordType, names};

use crate::text::latin1;

const LONGEST_NAME: usize = 253;
const LONGEST_ESCAPED_NAME: usize = LONGEST_NAME * 4 + 126;
const LONGEST_NAME_TEXT: usize = 600;

pub(crate) fn run(input: &[u8]) {
    match DnsMessage::parse(input) {
        Ok(message) => check(&message),
        Err(error) => assert_eq!(error.failure, DnsFailure::MalformedResponse, "{error}"),
    }

    let text = latin1(&input[..input.len().min(LONGEST_NAME_TEXT)]);
    if let Some(normalized) = names::normalize(&text) {
        assert!(normalized.len() <= LONGEST_NAME, "a normalized name is too long");
        assert_eq!(names::normalize(&normalized).as_deref(), Some(&*normalized), "normalizing twice differs");
    }

    match build_query(0x1234, &text, RecordType::TXT, &QueryOptions::default()) {
        Ok(query) => {
            assert!(query.len() <= MAX_QUERY_LENGTH, "a query of {} bytes", query.len());
            DnsMessage::parse(&query).expect("our own query is readable");
        }
        Err(error) => assert_eq!(error.failure, DnsFailure::InvalidRequest, "{error}"),
    }
}

fn check(message: &DnsMessage) {
    assert!(message.answers.len() <= usize::from(message.header.answer_count), "too many answers");
    assert!(message.authority.len() <= usize::from(message.header.authority_count), "too many authority records");
    for record in message.answers.iter().chain(&message.authority) {
        assert!(record.name.len() <= LONGEST_ESCAPED_NAME, "an owner name of {} bytes", record.name.len());
    }

    let _ = message.negative_ttl();
}
