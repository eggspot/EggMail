use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eggmail_core::EmailAddress;
use uuid::Uuid;

#[cfg(test)]
mod tests;

const MAX_ADDRESSES: usize = 4096;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct AddressKey {
    pub(super) key_id: u8,
    pub(super) tenant_id: Uuid,
    pub(super) domain_id: Uuid,
    pub(super) host: Arc<str>,
    pub(super) destination: String,
    pub(super) hour: i64,
}

pub(super) struct BounceAddressCache {
    max_addresses: usize,
    addresses: Mutex<HashMap<AddressKey, EmailAddress>>,
}

impl Default for BounceAddressCache {
    fn default() -> Self {
        Self::holding(MAX_ADDRESSES)
    }
}

impl BounceAddressCache {
    fn holding(max_addresses: usize) -> Self {
        Self { max_addresses, addresses: Mutex::default() }
    }

    pub(super) fn get_or_create(
        &self,
        key: AddressKey,
        create: impl FnOnce() -> Option<EmailAddress>,
    ) -> Option<EmailAddress> {
        if let Some(address) = self.lock().get(&key) {
            return Some(address.clone());
        }

        let address = create()?;
        let mut addresses = self.lock();
        if addresses.len() >= self.max_addresses {
            addresses.clear();
        }

        addresses.insert(key, address.clone());
        Some(address)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<AddressKey, EmailAddress>> {
        self.addresses.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
