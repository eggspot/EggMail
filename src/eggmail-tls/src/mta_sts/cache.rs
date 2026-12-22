use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use super::policy::MtaStsPolicy;

#[derive(Debug, Clone)]
pub(crate) struct CachedPolicy {
    pub(crate) id: String,
    pub(crate) policy: Arc<MtaStsPolicy>,
    pub(crate) fetched_at: Duration,
}

impl CachedPolicy {
    fn has_expired(&self, now: Duration) -> bool {
        now >= self.fetched_at + self.policy.max_age
    }
}

pub(crate) struct PolicyCache {
    entries: Mutex<HashMap<String, CachedPolicy>>,
    capacity: usize,
}

impl PolicyCache {
    pub(crate) fn new(capacity: usize) -> Self {
        Self { entries: Mutex::default(), capacity }
    }

    pub(crate) fn len(&self) -> usize {
        self.lock().len()
    }

    pub(crate) fn get(&self, domain: &str, now: Duration) -> Option<CachedPolicy> {
        let mut entries = self.lock();
        if entries.get(domain)?.has_expired(now) {
            entries.remove(domain);
        }

        entries.get(domain).cloned()
    }

    pub(crate) fn set(&self, domain: &str, entry: CachedPolicy) {
        let now = entry.fetched_at;
        let mut entries = self.lock();
        if entry.has_expired(now) {
            entries.remove(domain);
            return;
        }

        entries.insert(domain.to_owned(), entry);
        if entries.len() > self.capacity {
            entries.retain(|_, entry| !entry.has_expired(now));
        }

        if entries.len() > self.capacity {
            self.remove_oldest(&mut entries);
        }
    }

    fn remove_oldest(&self, entries: &mut HashMap<String, CachedPolicy>) {
        let excess = entries.len() - self.capacity;
        let removed = excess.max(self.capacity / 16);
        let mut ages: Vec<Duration> = entries.values().map(|entry| entry.fetched_at).collect();
        let (_, newest_removed, _) = ages.select_nth_unstable(removed - 1);
        let newest_removed = *newest_removed;
        let mut left = removed;
        entries.retain(|_, entry| {
            let is_kept = left == 0 || entry.fetched_at > newest_removed;
            left -= usize::from(!is_kept);
            is_kept
        });
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, CachedPolicy>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
