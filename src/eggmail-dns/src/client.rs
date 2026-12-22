use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::rand;
use eggmail_core::{BoxFuture, Clock, InFlight};
use tokio::time;

use crate::cache::{CacheKey, DnsCache};
use crate::error::{DnsError, DnsFailure};
use crate::message::DnsMessage;
use crate::names;
use crate::options::{DnsResolverOptions, InvalidDnsOptions};
use crate::query::{QueryOptions, build_query};
use crate::records::{DnsRecord, RecordData, RecordType, ResponseCode};
use crate::resolver::{DnsResolver, DnsResponse, DnsTransport};
use crate::transport::UdpTcpTransport;
use crate::wire;

type Outcome = Result<DnsResponse, DnsError>;

#[derive(Clone)]
pub struct DnsClient {
    shared: Arc<Shared>,
    in_flight: InFlight<CacheKey, Outcome>,
}

struct Shared {
    transport: Arc<dyn DnsTransport>,
    options: DnsResolverOptions,
    cache: Option<DnsCache>,
}

impl DnsClient {
    pub fn new(
        transport: Arc<dyn DnsTransport>,
        options: DnsResolverOptions,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, InvalidDnsOptions> {
        options.validate()?;
        let cache = (options.max_cache_entries > 0).then(|| DnsCache::new(options.max_cache_entries, clock));
        Ok(Self { shared: Arc::new(Shared { transport, options, cache }), in_flight: InFlight::default() })
    }

    pub fn over_network(options: DnsResolverOptions, clock: Arc<dyn Clock>) -> Result<Self, InvalidDnsOptions> {
        Self::new(Arc::new(UdpTcpTransport::new(options.clone())?), options, clock)
    }

    pub fn options(&self) -> &DnsResolverOptions {
        &self.shared.options
    }

    pub fn cached_entry_count(&self) -> usize {
        self.shared.cache.as_ref().map_or(0, DnsCache::len)
    }
}

impl DnsResolver for DnsClient {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> BoxFuture<'a, Outcome> {
        Box::pin(async move {
            let Some(name) = names::normalize(name) else {
                return Ok(DnsResponse::without_answers(ResponseCode::NAME_ERROR));
            };
            let key = CacheKey { name: name.into(), record_type };
            if let Some(cached) = self.shared.cached(&key) {
                return Ok(cached);
            }

            let shared = Arc::clone(&self.shared);
            let resolved = self.in_flight.join_or_start(key.clone(), move || {
                Box::pin(async move { shared.cached_or_resolved(&key).await })
            });
            let stopped = || Err(DnsError::new(DnsFailure::Unspecified, "DNS query stopped unexpectedly."));
            resolved.await.unwrap_or_else(stopped)
        })
    }
}

impl Shared {
    fn cached(&self, key: &CacheKey) -> Option<DnsResponse> {
        self.cache.as_ref()?.get(key)
    }

    fn remember(&self, key: &CacheKey, response: &DnsResponse) {
        if let Some(cache) = &self.cache
            && response.is_conclusive()
            && response.ttl > 0
        {
            cache.set(key.clone(), response.clone());
        }
    }

    async fn cached_or_resolved(&self, key: &CacheKey) -> Outcome {
        if let Some(cached) = self.cached(key) {
            return Ok(cached);
        }

        let response = self.resolve(&key.name, key.record_type).await?;
        self.remember(key, &response);
        Ok(response)
    }

    async fn resolve(&self, name: &str, record_type: RecordType) -> Outcome {
        let follows_cnames = !matches!(record_type, RecordType::CNAME | RecordType::ANY);
        let mut chain = Vec::new();
        let mut visited = HashSet::from([name.to_owned()]);
        let mut current = name.to_owned();
        let mut authenticated = true;
        loop {
            let message = self.exchange(&current, record_type).await?;
            authenticated &= message.has_authentic_data();
            if !matches!(message.code(), ResponseCode::NO_ERROR | ResponseCode::NAME_ERROR) {
                return Ok(DnsResponse::without_answers(message.code()));
            }

            let mut tail = current.clone();
            while let Some((cname, target)) = find_cname(&message.answers, &tail).filter(|_| follows_cnames) {
                if chain.len() >= self.options.max_cname_depth {
                    let limit = self.options.max_cname_depth;
                    return Err(limit_reached(format!("CNAME chain for '{name}' is longer than {limit}.")));
                }

                if !visited.insert(target.to_owned()) {
                    return Err(limit_reached(format!("CNAME loop while resolving '{name}'.")));
                }

                chain.push(cname.clone());
                target.clone_into(&mut tail);
            }

            let cname_count = chain.len();
            let is_wanted = |record: &&DnsRecord| {
                record.name == tail && (record_type == RecordType::ANY || record.data.record_type() == record_type)
            };
            chain.extend(message.answers.iter().filter(is_wanted).cloned());
            let has_data = chain.len() > cname_count;
            let is_finished = has_data
                || message.code() == ResponseCode::NAME_ERROR
                || message.negative_ttl().is_some()
                || tail == current;
            if is_finished {
                return Ok(self.response(&message, chain, has_data, authenticated));
            }

            current = tail;
        }
    }

    fn response(&self, last: &DnsMessage, answers: Vec<DnsRecord>, has_data: bool, authenticated: bool) -> DnsResponse {
        let lowest = answers.iter().map(|record| record.ttl).min().unwrap_or(u32::MAX);
        let options = &self.options;
        let ttl = if has_data {
            lowest.clamp(seconds(options.min_cache_ttl), seconds(options.max_cache_ttl))
        } else {
            let negative = last.negative_ttl().unwrap_or(seconds(options.default_negative_ttl));
            lowest.min(negative).min(seconds(options.negative_cache_max_ttl))
        };
        DnsResponse {
            code: last.code(),
            authenticated: options.trust_authenticated_data && authenticated,
            answers: answers.into(),
            ttl,
        }
    }

    async fn exchange(&self, name: &str, record_type: RecordType) -> Result<DnsMessage, DnsError> {
        let message = self.exchange_once(name, record_type, self.options.edns_udp_payload_size).await?;
        let refuses_edns =
            message.code() == ResponseCode::FORMAT_ERROR && self.options.edns_udp_payload_size.is_some();
        if refuses_edns { self.exchange_once(name, record_type, None).await } else { Ok(message) }
    }

    async fn exchange_once(
        &self,
        name: &str,
        record_type: RecordType,
        edns_udp_payload_size: Option<u16>,
    ) -> Result<DnsMessage, DnsError> {
        let query = self.query(name, record_type, edns_udp_payload_size)?;
        let limit = self.options.query_timeout;
        let response = time::timeout(limit, self.transport.exchange(&query)).await.map_err(|_| {
            DnsError::new(DnsFailure::Timeout, format!("DNS query for '{name}' took longer than {limit:?}."))
        })??;
        self.check(&query, &response)
    }

    fn query(
        &self,
        name: &str,
        record_type: RecordType,
        edns_udp_payload_size: Option<u16>,
    ) -> Result<Vec<u8>, DnsError> {
        let mut random = [0; 2 + wire::MAX_NAME_TEXT_LENGTH.div_ceil(8)];
        rand::fill(&mut random)
            .map_err(|_| DnsError::new(DnsFailure::Unspecified, "The system has no random numbers."))?;
        let [id_high, id_low, case_bits @ ..] = random;
        let options = QueryOptions {
            edns_udp_payload_size,
            dnssec_ok: self.options.request_dnssec_ok,
            authentic_data: self.options.trust_authenticated_data,
            checking_disabled: self.options.checking_disabled,
        };
        let id = u16::from_be_bytes([id_high, id_low]);
        if self.options.randomize_name_case {
            build_query(id, &with_random_case(name, &case_bits), record_type, &options)
        } else {
            build_query(id, name, record_type, &options)
        }
    }

    fn check(&self, query: &[u8], response: &[u8]) -> Result<DnsMessage, DnsError> {
        if !wire::is_response_to(query, response, self.options.randomize_name_case) {
            return Err(DnsError::mismatch("DNS response does not match the query (ID, question or flags)."));
        }

        let message = DnsMessage::parse(response)?;
        if message.is_truncated() {
            return Err(DnsError::mismatch("DNS response is truncated and was not retried over TCP."));
        }

        Ok(message)
    }
}

fn find_cname<'m>(answers: &'m [DnsRecord], owner: &str) -> Option<(&'m DnsRecord, &'m str)> {
    answers.iter().filter(|record| record.name == owner).find_map(|record| match &record.data {
        RecordData::Cname(target) => Some((record, target.as_str())),
        _ => None,
    })
}

fn with_random_case(name: &str, bits: &[u8]) -> String {
    let is_raised = |index: usize| bits.get(index / 8).is_some_and(|byte| byte >> (index % 8) & 1 == 1);
    name.char_indices().map(|(index, c)| if is_raised(index) { c.to_ascii_uppercase() } else { c }).collect()
}

fn limit_reached(message: String) -> DnsError {
    DnsError::new(DnsFailure::ResolutionLimit, message)
}

fn seconds(duration: Duration) -> u32 {
    u32::try_from(duration.as_secs()).unwrap_or(u32::MAX)
}
