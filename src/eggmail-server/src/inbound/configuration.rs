use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use eggmail_core::Jitter;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::records::{DomainStatus, InboundDomainConfiguration};
use eggmail_storage::rules::inbound_routing::{InboundLimits, ascii_domain};
use eggmail_storage::stores::config::ConfigStore;
use tokio::sync::Mutex;
use tokio::time::sleep;

use super::options::InboundReceiveOptions;
use crate::change_signal::ChangeSignal;
use crate::error::Result;

const MAX_REFRESH_JITTER: f64 = 0.1;
const LOG_SOURCE: &str = "inbound";
const COULD_NOT_LOAD: &str = "could not load the inbound domains and routes; the cached ones are used until they are \
                              too old, then mail is deferred with 451";

#[derive(Debug)]
pub struct InboundDomain {
    pub configuration: InboundDomainConfiguration,
    pub limits: InboundLimits,
    etag: String,
}

impl InboundDomain {
    pub fn is_served(&self) -> bool {
        self.configuration.tenant_enabled
            && matches!(self.configuration.domain_status, DomainStatus::Verified | DomainStatus::TemporaryFailure)
    }
}

type Domains = HashMap<String, Arc<InboundDomain>>;

struct Loaded {
    domains: Arc<Domains>,
    at: Duration,
}

pub struct InboundConfiguration {
    store: ConfigStore,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    changes: Arc<ChangeSignal>,
    options: Arc<InboundReceiveOptions>,
    loaded: RwLock<Option<Loaded>>,
    refreshing: Mutex<()>,
}

impl InboundConfiguration {
    pub fn new(
        store: ConfigStore,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
        changes: Arc<ChangeSignal>,
        options: Arc<InboundReceiveOptions>,
    ) -> Self {
        Self { store, clock, log, changes, options, loaded: RwLock::default(), refreshing: Mutex::default() }
    }

    pub fn age(&self) -> Option<Duration> {
        let loaded = self.loaded.read().unwrap_or_else(PoisonError::into_inner);
        loaded.as_ref().map(|loaded| self.clock.elapsed_since(loaded.at))
    }

    pub fn is_available(&self) -> bool {
        self.age().is_some_and(|age| age <= self.options.max_configuration_age)
    }

    pub fn find(&self, domain_name: &str) -> Option<Arc<InboundDomain>> {
        self.domains()?.get(&ascii_domain(domain_name)).cloned()
    }

    pub async fn refresh(&self) -> Result<()> {
        let _refreshing = self.refreshing.lock().await;
        let enabled = self.store.enabled_inbound_domains().await?;
        let previous = self.domains().unwrap_or_default();
        let mut domains = Domains::with_capacity(enabled.len());
        for configuration in enabled.into_iter().filter(|configuration| configuration.settings.enabled) {
            let key = ascii_domain(&configuration.domain_name);
            let etag = configuration.etag();
            let unchanged = previous.get(&key).filter(|domain| domain.etag == etag).cloned();
            let domain = unchanged.unwrap_or_else(|| Arc::new(self.domain_of(configuration, etag)));
            domains.insert(key, domain);
        }

        let loaded = Loaded { domains: Arc::new(domains), at: self.clock.monotonic() };
        *self.loaded.write().unwrap_or_else(PoisonError::into_inner) = Some(loaded);
        Ok(())
    }

    pub async fn run(&self) {
        let jitter = Jitter::default();
        loop {
            let version = self.changes.version();
            if let Err(error) = self.refresh().await {
                self.log.write(LogLevel::Warning, LOG_SOURCE, COULD_NOT_LOAD, Some(&error));
            }

            let interval = self.options.configuration_refresh_interval;
            tokio::select! {
                () = self.changes.changed_since(version) => {}
                () = sleep(interval + jitter.up_to(interval.mul_f64(MAX_REFRESH_JITTER))) => {}
            }
        }
    }

    fn domains(&self) -> Option<Arc<Domains>> {
        let loaded = self.loaded.read().unwrap_or_else(PoisonError::into_inner);
        loaded.as_ref().map(|loaded| Arc::clone(&loaded.domains))
    }

    fn domain_of(&self, configuration: InboundDomainConfiguration, etag: String) -> InboundDomain {
        let options = &self.options;
        let limits = InboundLimits::new(&configuration.settings, &options.ceilings, options.server_retention_days);
        InboundDomain { configuration, limits, etag }
    }
}
