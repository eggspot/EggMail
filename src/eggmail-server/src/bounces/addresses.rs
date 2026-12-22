use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::EmailAddress;
use eggmail_core::clock::Clock;
use eggmail_dsn::BounceTokens;
use eggmail_policy::sender_policy::DEFAULT_RETURN_PATH_LABEL;
use eggmail_storage::stores::config::ConfigStore;

use super::lookup_budget::LookupBudget;
use super::processor::MAX_TOKEN_AGE;
use crate::error::{Result, ServerError};

const HOST_LIFETIME: Duration = Duration::from_mins(1);
const MAX_KNOWN_HOSTS: usize = 1024;
const POSTMASTERS: [&str; 2] = ["postmaster", "abuse"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddressKind {
    Bounce,
    Refused,
    NotABounceAddress,
}

pub struct BounceAddresses {
    shared_domain: Option<String>,
    tokens: BounceTokens,
    config: ConfigStore,
    clock: Arc<dyn Clock>,
    budget: LookupBudget,
    known_hosts: Mutex<HashMap<String, KnownHost>>,
}

#[derive(Clone, Copy)]
struct KnownHost {
    is_return_path: bool,
    expires_at: Duration,
}

impl BounceAddresses {
    pub fn new(
        shared_domain: Option<&str>,
        tokens: BounceTokens,
        config: ConfigStore,
        clock: Arc<dyn Clock>,
    ) -> Self {
        let shared_domain = shared_domain.map(lower_case_host).filter(|domain| !domain.is_empty());
        let budget = LookupBudget::new(Arc::clone(&clock));
        Self { shared_domain, tokens, config, clock, budget, known_hosts: Mutex::default() }
    }

    pub async fn classify(&self, address: &EmailAddress, client: IpAddr) -> Result<AddressKind> {
        let Some(shared_domain) = &self.shared_domain else {
            return Ok(AddressKind::NotABounceAddress);
        };

        let host = lower_case_host(address.domain());
        let has_token = self.has_valid_token(address.local_part());
        if host == *shared_domain {
            let is_postmaster = POSTMASTERS.iter().any(|name| address.local_part().eq_ignore_ascii_case(name));
            return Ok(if has_token || is_postmaster { AddressKind::Bounce } else { AddressKind::Refused });
        }

        let Some(registered) = registered_domain_of(&host) else {
            return Ok(AddressKind::NotABounceAddress);
        };
        let is_return_path = match self.known_host(&host) {
            Some(known) => known,
            None if has_token => self.look_up(&host, registered, client).await?,
            None => false,
        };
        Ok(match (is_return_path, has_token) {
            (true, true) => AddressKind::Bounce,
            (true, false) => AddressKind::Refused,
            (false, _) => AddressKind::NotABounceAddress,
        })
    }

    pub fn has_valid_token(&self, local_part: &str) -> bool {
        self.tokens.decode(local_part, self.clock.now(), MAX_TOKEN_AGE).is_some()
    }

    pub fn lookup_budget(&self) -> &LookupBudget {
        &self.budget
    }

    async fn look_up(&self, host: &str, registered: &str, client: IpAddr) -> Result<bool> {
        if !self.budget.try_spend(client) {
            return Err(ServerError::new("too many bounce addresses are being looked up"));
        }

        let domain = self.config.find_domain(registered).await?;
        let is_return_path = domain.is_some_and(|domain| {
            domain.return_path_verified
                && domain.return_path_host.is_some_and(|verified| lower_case_host(&verified) == host)
        });
        self.remember(host, is_return_path);
        Ok(is_return_path)
    }

    fn known_host(&self, host: &str) -> Option<bool> {
        let now = self.clock.monotonic();
        self.hosts().get(host).filter(|known| known.expires_at > now).map(|known| known.is_return_path)
    }

    fn remember(&self, host: &str, is_return_path: bool) {
        let now = self.clock.monotonic();
        let mut hosts = self.hosts();
        if hosts.len() >= MAX_KNOWN_HOSTS && !hosts.contains_key(host) {
            make_room(&mut hosts, now);
        }

        hosts.insert(host.to_owned(), KnownHost { is_return_path, expires_at: now + HOST_LIFETIME });
    }

    fn hosts(&self) -> MutexGuard<'_, HashMap<String, KnownHost>> {
        self.known_hosts.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn make_room(hosts: &mut HashMap<String, KnownHost>, now: Duration) {
    hosts.retain(|_, known| known.expires_at > now);
    if hosts.len() < MAX_KNOWN_HOSTS {
        return;
    }

    let mut expiries: Vec<Duration> = hosts.values().map(|known| known.expires_at).collect();
    let (_, last_dropped, _) = expiries.select_nth_unstable(MAX_KNOWN_HOSTS / 8);
    let last_dropped = *last_dropped;
    hosts.retain(|_, known| known.expires_at > last_dropped);
}

fn registered_domain_of(host: &str) -> Option<&str> {
    let (label, registered) = host.split_once('.')?;
    (label == DEFAULT_RETURN_PATH_LABEL && !registered.is_empty()).then_some(registered)
}

fn lower_case_host(host: &str) -> String {
    host.trim().trim_end_matches('.').to_ascii_lowercase()
}
