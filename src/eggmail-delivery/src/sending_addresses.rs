use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, PoisonError, RwLock};

use eggmail_smtp_client::Target;
use eggmail_storage::StorageError;
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SendingFrom {
    pub(crate) address: IpAddr,
    pub(crate) host_name: String,
}

#[derive(Default)]
pub(crate) struct SendingAddresses(RwLock<Arc<HashMap<Uuid, SendingFrom>>>);

impl SendingAddresses {
    pub(crate) async fn load(&self, config: &ConfigStore) -> Result<(), StorageError> {
        let usable: HashMap<Uuid, SendingFrom> = config
            .sending_addresses()
            .await?
            .into_iter()
            .filter(|address| address.enabled)
            .filter_map(|address| {
                let from = SendingFrom { address: address.address.parse().ok()?, host_name: address.host_name };
                Some((address.id, from))
            })
            .collect();
        let chosen = if usable.is_empty() { Vec::new() } else { config.tenants_with_a_sending_address().await? };
        let of_tenants =
            chosen.into_iter().filter_map(|(tenant, address)| Some((tenant, usable.get(&address)?.clone())));
        let of_tenants = Arc::new(of_tenants.collect());
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = of_tenants;
        Ok(())
    }

    pub(crate) fn of(&self, tenant_id: Uuid) -> Option<SendingFrom> {
        self.0.read().unwrap_or_else(PoisonError::into_inner).get(&tenant_id).cloned()
    }
}

impl SendingFrom {
    pub(crate) fn reaches(&self, destination: IpAddr) -> bool {
        self.address.is_ipv4() == destination.is_ipv4()
    }

    pub(crate) fn apply(from: Option<&Self>, target: Target) -> Target {
        match from.filter(|from| from.reaches(target.address.ip())) {
            Some(from) => {
                Target { local_address: Some(from.address), host_name: Some(from.host_name.clone()), ..target }
            }
            None => target,
        }
    }

    pub(crate) fn reachable_first(from: Option<&Self>, addresses: &[IpAddr], port: u16) -> Vec<SocketAddr> {
        let mut addresses = addresses.to_vec();
        if let Some(from) = from {
            addresses.sort_by_key(|address| !from.reaches(*address));
        }

        addresses.into_iter().map(|address| SocketAddr::new(address, port)).collect()
    }
}

#[cfg(test)]
mod tests;
