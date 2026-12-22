use std::future::{pending, ready};
use std::sync::Arc;

use eggmail_core::BoxFuture;
use eggmail_dns::{DnsError, DnsFailure, DnsResolver, DnsResponse, RecordType, ResponseCode};
use eggmail_testkit::StaticDns;

pub(crate) struct UnreachableDns;

pub(crate) struct SilentDns;

pub(crate) struct AlwaysAnswers(pub(crate) ResponseCode);

pub(crate) struct UnreachableFor {
    pub(crate) record_type: RecordType,
    pub(crate) working: Arc<StaticDns>,
}

type Answer<'a> = BoxFuture<'a, Result<DnsResponse, DnsError>>;

impl DnsResolver for UnreachableDns {
    fn query<'a>(&'a self, _: &'a str, _: RecordType) -> Answer<'a> {
        Box::pin(ready(Err(no_answer())))
    }
}

impl DnsResolver for SilentDns {
    fn query<'a>(&'a self, _: &'a str, _: RecordType) -> Answer<'a> {
        Box::pin(pending())
    }
}

impl DnsResolver for AlwaysAnswers {
    fn query<'a>(&'a self, _: &'a str, _: RecordType) -> Answer<'a> {
        Box::pin(ready(Ok(DnsResponse::without_answers(self.0))))
    }
}

impl DnsResolver for UnreachableFor {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> Answer<'a> {
        if record_type == self.record_type {
            Box::pin(ready(Err(no_answer())))
        } else {
            self.working.query(name, record_type)
        }
    }
}

fn no_answer() -> DnsError {
    DnsError::new(DnsFailure::Timeout, "no answer")
}
