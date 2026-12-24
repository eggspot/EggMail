use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::Clock;

use crate::records::RecordType;
use crate::resolver::DnsResponse;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct CacheKey {
    pub(crate) name: Arc<str>,
    pub(crate) record_type: RecordType,
}

pub(crate) struct DnsCache {
    capacity: usize,
    clock: Arc<dyn Clock>,
    entries: Mutex<Entries>,
}

#[derive(Default)]
struct Entries {
    by_key: HashMap<CacheKey, Entry>,
    by_last_use: BTreeMap<u64, CacheKey>,
    uses: u64,
}

struct Entry {
    response: DnsResponse,
    stored_at: Duration,
    last_use: u64,
}

impl DnsCache {
    pub(crate) fn new(capacity: usize, clock: Arc<dyn Clock>) -> Self {
        Self { capacity, clock, entries: Mutex::default() }
    }

    pub(crate) fn len(&self) -> usize {
        self.lock().by_key.len()
    }

    pub(crate) fn get(&self, key: &CacheKey) -> Option<DnsResponse> {
        let now = self.clock.monotonic();
        let mut entries = self.lock();
        let entry = entries.by_key.get(key)?;
        let age = u32::try_from(now.saturating_sub(entry.stored_at).as_secs()).unwrap_or(u32::MAX);
        if age >= entry.response.ttl {
            entries.remove(key);
            return None;
        }

        let response = DnsResponse { ttl: entry.response.ttl - age, ..entry.response.clone() };
        entries.touch(key);
        Some(response)
    }

    pub(crate) fn set(&self, key: CacheKey, response: DnsResponse) {
        let stored_at = self.clock.monotonic();
        let mut entries = self.lock();
        entries.remove(&key);
        while entries.by_key.len() >= self.capacity {
            entries.remove_least_recently_used();
        }

        entries.uses += 1;
        let last_use = entries.uses;
        entries.by_last_use.insert(last_use, key.clone());
        entries.by_key.insert(key, Entry { response, stored_at, last_use });
    }

    fn lock(&self) -> MutexGuard<'_, Entries> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Entries {
    fn remove(&mut self, key: &CacheKey) {
        if let Some(entry) = self.by_key.remove(key) {
            self.by_last_use.remove(&entry.last_use);
        }
    }

    fn remove_least_recently_used(&mut self) {
        if let Some((_, key)) = self.by_last_use.pop_first() {
            self.by_key.remove(&key);
        }
    }

    fn touch(&mut self, key: &CacheKey) {
        self.uses += 1;
        if let Some(entry) = self.by_key.get_mut(key) {
            if let Some(key) = self.by_last_use.remove(&entry.last_use) {
                self.by_last_use.insert(self.uses, key);
            }

            entry.last_use = self.uses;
        }
    }
}
