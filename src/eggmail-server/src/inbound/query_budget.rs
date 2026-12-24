use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use eggmail_core::BoxFuture;
use eggmail_dns::{DnsError, DnsResolver, DnsResponse, RecordType, ResponseCode};

pub struct QueryBudget {
    dns: Arc<dyn DnsResolver>,
    max_queries: usize,
    used: AtomicUsize,
}

impl QueryBudget {
    pub fn new(dns: Arc<dyn DnsResolver>, max_queries: usize) -> Self {
        Self { dns, max_queries, used: AtomicUsize::new(0) }
    }
}

impl DnsResolver for QueryBudget {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        if self.used.fetch_add(1, Ordering::Relaxed) >= self.max_queries {
            return Box::pin(async { Ok(DnsResponse::without_answers(ResponseCode::SERVER_FAILURE)) });
        }

        self.dns.query(name, record_type)
    }
}
