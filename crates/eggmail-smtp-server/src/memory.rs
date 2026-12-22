use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eggmail_core::connection_limits::client_network;

#[derive(Debug)]
pub struct MemoryBudget {
    limit: u64,
    used: AtomicU64,
}

impl MemoryBudget {
    pub fn new(limit: u64) -> Self {
        Self { limit, used: AtomicU64::new(0) }
    }

    pub fn used(&self) -> u64 {
        self.used.load(Ordering::Acquire)
    }

    fn reserve(&self, bytes: u64) -> bool {
        self.used
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |used| within(self.limit, used, bytes))
            .is_ok()
    }

    fn release(&self, bytes: u64) {
        self.used.fetch_sub(bytes, Ordering::AcqRel);
    }
}

fn within(limit: u64, used: u64, bytes: u64) -> Option<u64> {
    used.checked_add(bytes).filter(|total| *total <= limit)
}

#[derive(Debug)]
pub struct NetworkBudgets {
    limit_per_network: u64,
    used: Mutex<HashMap<IpAddr, u64>>,
}

impl NetworkBudgets {
    pub fn new(limit_per_network: u64) -> Self {
        Self { limit_per_network, used: Mutex::default() }
    }

    fn reserve(&self, network: IpAddr, bytes: u64) -> bool {
        let mut used = self.lock();
        let current = used.get(&network).copied().unwrap_or(0);
        let Some(total) = within(self.limit_per_network, current, bytes) else {
            return false;
        };
        used.insert(network, total);
        true
    }

    fn release(&self, network: IpAddr, bytes: u64) {
        let mut used = self.lock();
        if let Some(current) = used.get_mut(&network) {
            *current -= bytes;
            if *current == 0 {
                used.remove(&network);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<IpAddr, u64>> {
        self.used.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Debug, Clone)]
pub struct MemoryShare {
    parts: Arc<Parts>,
}

#[derive(Debug)]
struct Parts {
    server: Arc<MemoryBudget>,
    listener: Option<Arc<MemoryBudget>>,
    networks: Option<Arc<NetworkBudgets>>,
    network: IpAddr,
}

impl MemoryShare {
    pub fn new(
        server: Arc<MemoryBudget>,
        listener: Option<Arc<MemoryBudget>>,
        networks: Option<Arc<NetworkBudgets>>,
        client: IpAddr,
    ) -> Self {
        Self { parts: Arc::new(Parts { server, listener, networks, network: client_network(client) }) }
    }

    pub fn nothing_reserved(&self) -> MemoryReservation {
        MemoryReservation { share: self.clone(), bytes: 0 }
    }

    pub fn reserve(&self, bytes: u64) -> Option<MemoryReservation> {
        let mut reservation = self.nothing_reserved();
        reservation.grow_to(bytes).then_some(reservation)
    }

    fn take(&self, bytes: u64) -> bool {
        let Parts { server, listener, networks, network } = &*self.parts;
        if listener.as_ref().is_some_and(|listener| !listener.reserve(bytes)) {
            return false;
        }

        if networks.as_ref().is_some_and(|networks| !networks.reserve(*network, bytes)) {
            self.give_back_to_listener(bytes);
            return false;
        }

        if !server.reserve(bytes) {
            self.give_back_to_network(bytes);
            self.give_back_to_listener(bytes);
            return false;
        }

        true
    }

    fn give_back(&self, bytes: u64) {
        self.give_back_to_listener(bytes);
        self.give_back_to_network(bytes);
        self.parts.server.release(bytes);
    }

    fn give_back_to_listener(&self, bytes: u64) {
        if let Some(listener) = &self.parts.listener {
            listener.release(bytes);
        }
    }

    fn give_back_to_network(&self, bytes: u64) {
        if let Some(networks) = &self.parts.networks {
            networks.release(self.parts.network, bytes);
        }
    }
}

#[derive(Debug)]
#[must_use = "the memory is given back when this is dropped"]
pub struct MemoryReservation {
    share: MemoryShare,
    bytes: u64,
}

impl MemoryReservation {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    pub fn grow_to(&mut self, bytes: u64) -> bool {
        let missing = bytes.saturating_sub(self.bytes);
        let is_taken = missing == 0 || self.share.take(missing);
        if is_taken {
            self.bytes += missing;
        }

        is_taken
    }

    pub fn release(&mut self) {
        let bytes = std::mem::take(&mut self.bytes);
        if bytes > 0 {
            self.share.give_back(bytes);
        }
    }
}

impl Drop for MemoryReservation {
    fn drop(&mut self) {
        self.release();
    }
}
