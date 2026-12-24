use std::sync::Arc;

use eggmail_core::BoxFuture;

use crate::error::DnsError;
use crate::records::{DnsRecord, RecordType, ResponseCode};

const MAX_ALIASES: usize = 8;

pub trait DnsResolver: Send + Sync {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>>;
}

pub trait DnsTransport: Send + Sync {
    fn exchange<'a>(&'a self, query: &'a [u8]) -> BoxFuture<'a, Result<Vec<u8>, DnsError>>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsResponse {
    pub code: ResponseCode,
    pub authenticated: bool,
    pub answers: Arc<[DnsRecord]>,
    pub ttl: u32,
}

impl DnsResponse {
    pub fn without_answers(code: ResponseCode) -> Self {
        Self { code, authenticated: false, answers: Arc::default(), ttl: 0 }
    }

    pub fn is_success(&self) -> bool {
        self.code == ResponseCode::NO_ERROR
    }

    pub fn is_missing_name(&self) -> bool {
        self.code == ResponseCode::NAME_ERROR
    }

    pub fn is_conclusive(&self) -> bool {
        self.is_success() || self.is_missing_name()
    }

    pub fn alias_target_of<'a>(&'a self, name: &'a str) -> Option<&'a str> {
        let mut current = name;
        for _ in 0..MAX_ALIASES {
            let mut records = self.answers.iter().filter(|record| record.name == current);
            let Some(target) = records.find_map(DnsRecord::canonical_name) else {
                break;
            };
            current = target;
        }

        (current != name).then_some(current)
    }
}
