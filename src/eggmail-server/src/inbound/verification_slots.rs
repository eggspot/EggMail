use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eggmail_core::connection_limits::client_network;
use eggmail_core::metrics::RaisedGauge;

use super::metrics;

pub struct VerificationSlots {
    max_total: usize,
    max_per_network: usize,
    in_use: Mutex<InUse>,
}

#[derive(Default)]
struct InUse {
    total: usize,
    by_network: HashMap<IpAddr, usize>,
}

#[must_use = "the slot is free again when this is dropped"]
pub struct VerificationSlot {
    slots: Arc<VerificationSlots>,
    network: IpAddr,
    _in_use: RaisedGauge,
}

impl VerificationSlots {
    pub fn new(max_total: usize, max_per_network: usize) -> Arc<Self> {
        Arc::new(Self { max_total, max_per_network, in_use: Mutex::default() })
    }

    pub fn has_free_slot_for(&self, client: IpAddr) -> bool {
        self.has_free_slot(&self.lock(), slot_network(client))
    }

    pub fn try_acquire(self: &Arc<Self>, client: IpAddr) -> Option<VerificationSlot> {
        let network = slot_network(client);
        let mut in_use = self.lock();
        if !self.has_free_slot(&in_use, network) {
            return None;
        }

        in_use.total += 1;
        *in_use.by_network.entry(network).or_default() += 1;
        Some(VerificationSlot {
            slots: Arc::clone(self),
            network,
            _in_use: metrics::VERIFICATION_SLOTS_IN_USE.raised(),
        })
    }

    pub fn in_use(&self) -> usize {
        self.lock().total
    }

    fn has_free_slot(&self, in_use: &InUse, network: IpAddr) -> bool {
        in_use.total < self.max_total && in_use.by_network.get(&network).is_none_or(|used| *used < self.max_per_network)
    }

    fn release(&self, network: IpAddr) {
        let mut in_use = self.lock();
        in_use.total -= 1;
        if let Some(used) = in_use.by_network.get_mut(&network) {
            *used -= 1;
            if *used == 0 {
                in_use.by_network.remove(&network);
            }
        }
    }

    fn lock(&self) -> MutexGuard<'_, InUse> {
        self.in_use.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Drop for VerificationSlot {
    fn drop(&mut self) {
        self.slots.release(self.network);
    }
}

fn slot_network(client: IpAddr) -> IpAddr {
    match client_network(client) {
        IpAddr::V4(address) => {
            let [first, second, third, _] = address.octets();
            IpAddr::V4(Ipv4Addr::new(first, second, third, 0))
        }
        network => network,
    }
}
