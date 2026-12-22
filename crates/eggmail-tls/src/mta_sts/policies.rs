use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::{Clock, InFlight, host_names};
use eggmail_dns::{DnsResolver, RecordType};
use tokio::time;

use super::cache::{CachedPolicy, PolicyCache};
use super::fetcher::MtaStsFetcher;
use super::policy::{MtaStsMode, MtaStsPolicy};
use super::record::select_id;
use crate::failure::TlsFailure;

#[derive(Debug, Clone)]
pub struct MtaStsOptions {
    pub revalidate_after: Duration,
    pub failure_backoff: Duration,
    pub lookup_timeout: Duration,
    pub max_cached_policies: usize,
    pub max_remembered_failures: usize,
}

impl Default for MtaStsOptions {
    fn default() -> Self {
        Self {
            revalidate_after: Duration::from_secs(24 * 3600),
            failure_backoff: Duration::from_secs(5 * 60),
            lookup_timeout: Duration::from_secs(60),
            max_cached_policies: 50_000,
            max_remembered_failures: 10_000,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtaStsSource {
    None,
    Fetched,
    Cache,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtaStsLookup {
    pub source: MtaStsSource,
    pub policy: Option<Arc<MtaStsPolicy>>,
    pub policy_id: Option<String>,
    pub failure: Option<TlsFailure>,
    pub detail: Option<String>,
}

impl MtaStsLookup {
    pub fn without_policy() -> Self {
        Self { source: MtaStsSource::None, policy: None, policy_id: None, failure: None, detail: None }
    }

    pub fn active_policy(&self) -> Option<&Arc<MtaStsPolicy>> {
        self.policy.as_ref().filter(|policy| policy.mode != MtaStsMode::None)
    }

    fn from_cache_or_nothing(cached: Option<CachedPolicy>) -> Self {
        match cached {
            Some(CachedPolicy { id, policy, .. }) => Self {
                source: MtaStsSource::Cache,
                policy: Some(policy),
                policy_id: Some(id),
                ..Self::without_policy()
            },
            None => Self::without_policy(),
        }
    }

    fn with_detail(self, detail: impl Into<String>) -> Self {
        Self { detail: Some(detail.into()), ..self }
    }
}

pub struct MtaStsPolicies {
    shared: Arc<Shared>,
    in_flight: InFlight<String, MtaStsLookup>,
}

struct Shared {
    dns: Arc<dyn DnsResolver>,
    fetcher: MtaStsFetcher,
    cache: PolicyCache,
    retry_after: Mutex<HashMap<String, Duration>>,
    clock: Arc<dyn Clock>,
    options: MtaStsOptions,
}

impl MtaStsPolicies {
    pub fn new(
        dns: Arc<dyn DnsResolver>,
        fetcher: MtaStsFetcher,
        clock: Arc<dyn Clock>,
        options: MtaStsOptions,
    ) -> Self {
        let cache = PolicyCache::new(options.max_cached_policies.max(1));
        let shared = Shared { dns, fetcher, cache, retry_after: Mutex::default(), clock, options };
        Self { shared: Arc::new(shared), in_flight: InFlight::default() }
    }

    pub fn cached_policy_count(&self) -> usize {
        self.shared.cache.len()
    }

    pub async fn find(&self, domain: &str) -> MtaStsLookup {
        let Some(domain) = host_names::normalize(domain) else {
            return MtaStsLookup::without_policy().with_detail("invalid domain");
        };
        let shared = Arc::clone(&self.shared);
        let key = domain.clone();
        let found = self.in_flight.join_or_start(key, move || {
            Box::pin(async move { shared.find_in_time(&domain).await })
        });
        found.await.unwrap_or_else(|| MtaStsLookup::without_policy().with_detail("lookup stopped unexpectedly"))
    }
}

impl Shared {
    async fn find_in_time(&self, domain: &str) -> MtaStsLookup {
        match time::timeout(self.options.lookup_timeout, self.find(domain)).await {
            Ok(found) => found,
            Err(_) => MtaStsLookup::from_cache_or_nothing(self.cached(domain)).with_detail("lookup timed out"),
        }
    }

    async fn find(&self, domain: &str) -> MtaStsLookup {
        let published_id = match self.published_id(domain).await {
            Ok(id) => id,
            Err(problem) => return MtaStsLookup::from_cache_or_nothing(self.cached(domain)).with_detail(problem),
        };
        let cached = self.cached(domain);
        let now = self.clock.monotonic();
        let is_current = cached.as_ref().is_some_and(|cached| {
            cached.id == published_id
                && now.saturating_sub(cached.fetched_at) < self.options.revalidate_after
        });
        if is_current {
            return MtaStsLookup::from_cache_or_nothing(cached);
        }

        if self.is_backing_off(domain, now) {
            return MtaStsLookup::from_cache_or_nothing(cached).with_detail("recent fetch failure; backing off");
        }

        match self.fetcher.fetch(domain).await {
            Ok(policy) => self.keep(domain, published_id, policy, now),
            Err(error) => {
                self.remember_failure(domain, now);
                let failure = Some(error.tls_failure());
                MtaStsLookup { failure, ..MtaStsLookup::from_cache_or_nothing(cached).with_detail(error.detail) }
            }
        }
    }

    async fn published_id(&self, domain: &str) -> Result<String, String> {
        let response = self.dns.query(&format!("_mta-sts.{domain}"), RecordType::TXT).await;
        let response = response.map_err(|error| format!("TXT lookup failed: {error}"))?;
        if !response.is_conclusive() {
            return Err(format!("TXT lookup failed ({})", response.code));
        }

        let id = select_id(response.answers.iter().filter_map(|record| record.text()));
        id.ok_or_else(|| "no valid MTA-STS TXT record".to_owned())
    }

    fn cached(&self, domain: &str) -> Option<CachedPolicy> {
        self.cache.get(domain, self.clock.monotonic())
    }

    fn keep(&self, domain: &str, id: String, policy: MtaStsPolicy, now: Duration) -> MtaStsLookup {
        self.retry_after.lock().unwrap_or_else(PoisonError::into_inner).remove(domain);
        let policy = Arc::new(policy);
        self.cache.set(domain, CachedPolicy { id: id.clone(), policy: Arc::clone(&policy), fetched_at: now });
        MtaStsLookup {
            source: MtaStsSource::Fetched,
            policy: Some(policy),
            policy_id: Some(id),
            ..MtaStsLookup::without_policy()
        }
    }

    fn is_backing_off(&self, domain: &str, now: Duration) -> bool {
        let retry_after = self.retry_after.lock().unwrap_or_else(PoisonError::into_inner);
        retry_after.get(domain).is_some_and(|until| *until > now)
    }

    fn remember_failure(&self, domain: &str, now: Duration) {
        let mut retry_after = self.retry_after.lock().unwrap_or_else(PoisonError::into_inner);
        if retry_after.len() >= self.options.max_remembered_failures {
            retry_after.retain(|_, until| *until > now);
        }

        if retry_after.len() < self.options.max_remembered_failures {
            retry_after.insert(domain.to_owned(), now + self.options.failure_backoff);
        }
    }
}
