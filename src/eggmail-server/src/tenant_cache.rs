use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::clock::Clock;
use uuid::Uuid;

use crate::change_signal::ChangeSignal;

const SWEEP_SIZE: usize = 1024;

pub struct TenantCache<V> {
    lifetime: Duration,
    clock: Arc<dyn Clock>,
    changes: Arc<ChangeSignal>,
    entries: Mutex<HashMap<Uuid, Entry<V>>>,
}

struct Entry<V> {
    value: V,
    loaded_at: Duration,
    version: u64,
}

impl<V: Clone> TenantCache<V> {
    pub fn new(lifetime: Duration, clock: Arc<dyn Clock>, changes: Arc<ChangeSignal>) -> Self {
        Self { lifetime, clock, changes, entries: Mutex::default() }
    }

    pub async fn get_or_load<E>(&self, tenant_id: Uuid, load: impl Future<Output = Result<V, E>>) -> Result<V, E> {
        let version = self.changes.version();
        if let Some(value) = self.current(tenant_id, version) {
            return Ok(value);
        }

        let loaded_at = self.clock.monotonic();
        let value = load.await?;
        let mut entries = self.lock();
        if entries.len() >= SWEEP_SIZE {
            entries.retain(|_, entry| self.is_current(entry, version));
        }

        entries.insert(tenant_id, Entry { value: value.clone(), loaded_at, version });
        Ok(value)
    }

    fn current(&self, tenant_id: Uuid, version: u64) -> Option<V> {
        self.lock().get(&tenant_id).filter(|entry| self.is_current(entry, version)).map(|entry| entry.value.clone())
    }

    fn is_current(&self, entry: &Entry<V>, version: u64) -> bool {
        entry.version == version && self.clock.elapsed_since(entry.loaded_at) < self.lifetime
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<Uuid, Entry<V>>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
