use std::net::IpAddr;
use std::sync::Arc;

use eggmail_core::IpNetwork;
use eggmail_core::network_addresses::is_publicly_routable;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Reach {
    Public { and_networks: Arc<[IpNetwork]> },
    Anywhere,
}

impl Reach {
    pub fn public() -> Self {
        Self::public_and(Arc::new([]))
    }

    pub fn public_and(networks: Arc<[IpNetwork]>) -> Self {
        Self::Public { and_networks: networks }
    }

    pub fn includes(&self, address: IpAddr) -> bool {
        match self {
            Self::Public { and_networks } => {
                is_publicly_routable(address) || and_networks.iter().any(|network| network.contains(address))
            }
            Self::Anywhere => true,
        }
    }
}
