use std::net::Ipv4Addr;

use eggmail_core::BoxFuture;
use eggmail_dns::{DnsError, DnsRecord, DnsResolver, DnsResponse, RecordData, RecordType, ResponseCode};

const TTL: u32 = 300;

pub(crate) struct SameEverywhere {
    text: String,
    address: Option<Ipv4Addr>,
}

impl SameEverywhere {
    pub(crate) fn with_text(text: impl Into<String>) -> Self {
        Self { text: text.into(), address: None }
    }

    pub(crate) fn and_address(self, address: Ipv4Addr) -> Self {
        Self { address: Some(address), ..self }
    }

    fn answer(&self, name: &str, record_type: RecordType) -> DnsResponse {
        let data = match record_type {
            RecordType::TXT => Some(RecordData::Txt(self.text.clone())),
            RecordType::A => self.address.map(RecordData::A),
            _ => None,
        };
        match data {
            Some(data) => DnsResponse {
                code: ResponseCode::NO_ERROR,
                authenticated: false,
                answers: [DnsRecord { name: name.to_owned(), ttl: TTL, data }].into(),
                ttl: TTL,
            },
            None => DnsResponse { ttl: TTL, ..DnsResponse::without_answers(ResponseCode::NAME_ERROR) },
        }
    }
}

impl DnsResolver for SameEverywhere {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        Box::pin(std::future::ready(Ok(self.answer(name, record_type))))
    }
}
