use std::collections::{HashMap, VecDeque};
use std::hash::Hash;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eggmail_core::clock::Clock;
use eggmail_core::connection_limits::client_network;
use uuid::Uuid;

use super::metrics;

pub const MAX_ENTRIES: usize = 100_000;
const SECONDS_PER_WINDOW: i64 = 60;

pub struct InboundRateLimiter {
    clock: Arc<dyn Clock>,
    counters: Mutex<Counters>,
}

struct Counters {
    domains: WindowCounter<Uuid>,
    remotes: WindowCounter<(Uuid, IpAddr)>,
}

#[derive(Debug, Clone, Copy)]
pub struct MessagesPerMinute {
    pub of_domain: i64,
    pub of_remote: i64,
}

impl InboundRateLimiter {
    pub fn new(clock: Arc<dyn Clock>, max_entries: usize) -> Self {
        let counters = Counters {
            domains: WindowCounter::new("domain", max_entries),
            remotes: WindowCounter::new("remote", max_entries),
        };
        Self { clock, counters: Mutex::new(counters) }
    }

    pub fn allows(&self, domain_id: Uuid, client: IpAddr, limits: MessagesPerMinute) -> bool {
        self.lock().allow(domain_id, client_network(client), limits, self.window())
    }

    pub fn try_count(&self, domain_id: Uuid, client: IpAddr, limits: MessagesPerMinute) -> bool {
        let (network, window) = (client_network(client), self.window());
        let mut counters = self.lock();
        if !counters.allow(domain_id, network, limits, window) {
            return false;
        }

        counters.domains.add(domain_id, window);
        counters.remotes.add((domain_id, network), window);
        true
    }

    pub fn domain_entries(&self) -> usize {
        self.lock().domains.len()
    }

    pub fn remote_entries(&self) -> usize {
        self.lock().remotes.len()
    }

    fn window(&self) -> i64 {
        self.clock.now().unix_timestamp().div_euclid(SECONDS_PER_WINDOW)
    }

    fn lock(&self) -> MutexGuard<'_, Counters> {
        self.counters.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Counters {
    fn allow(&self, domain_id: Uuid, network: IpAddr, limits: MessagesPerMinute, window: i64) -> bool {
        self.domains.count(&domain_id, window) < limits.of_domain
            && self.remotes.count(&(domain_id, network), window) < limits.of_remote
    }
}

pub struct WindowCounter<K> {
    name: &'static str,
    max_entries: usize,
    entries: HashMap<K, WindowCount>,
    arrivals: VecDeque<K>,
}

#[derive(Clone, Copy)]
struct WindowCount {
    window: i64,
    count: i64,
}

impl<K: Copy + Eq + Hash> WindowCounter<K> {
    pub fn new(name: &'static str, max_entries: usize) -> Self {
        Self { name, max_entries: max_entries.max(1), entries: HashMap::new(), arrivals: VecDeque::new() }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn count(&self, key: &K, window: i64) -> i64 {
        self.entries.get(key).filter(|entry| entry.window == window).map_or(0, |entry| entry.count)
    }

    pub fn add(&mut self, key: K, window: i64) -> i64 {
        if let Some(entry) = self.entries.get_mut(&key).filter(|entry| entry.window == window) {
            entry.count += 1;
            return entry.count;
        }

        if self.entries.len() >= self.max_entries && !self.entries.contains_key(&key) {
            self.make_room(window);
        }

        self.entries.insert(key, WindowCount { window, count: 1 });
        self.arrivals.push_back(key);
        if self.arrivals.len() > 2 * self.max_entries {
            self.forget_repeated_arrivals();
        }

        1
    }

    fn forget_repeated_arrivals(&mut self) {
        self.arrivals = self.entries.keys().copied().collect();
    }

    fn make_room(&mut self, window: i64) {
        let before = self.entries.len();
        self.entries.retain(|_, entry| entry.window >= window);
        if self.entries.len() == before {
            self.drop_oldest((self.max_entries / 16).max(1));
        }

        metrics::LIMITER_EVICTIONS.add_for(&[self.name], (before - self.entries.len()) as u64);
    }

    fn drop_oldest(&mut self, count: usize) {
        let target = self.entries.len().saturating_sub(count);
        while self.entries.len() > target
            && let Some(key) = self.arrivals.pop_front()
        {
            self.entries.remove(&key);
        }
    }
}
