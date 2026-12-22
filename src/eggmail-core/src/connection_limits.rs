use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

const NETWORK_SEGMENTS: usize = 4;

pub fn client_network(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V6(address) => {
            let mut segments = address.segments();
            segments[NETWORK_SEGMENTS..].fill(0);
            IpAddr::V6(Ipv6Addr::from(segments))
        }
        address => address,
    }
}

pub struct ConnectionLimits {
    max_total: usize,
    max_per_network: usize,
    open: Mutex<OpenConnections>,
}

#[derive(Default)]
struct OpenConnections {
    total: usize,
    per_network: HashMap<IpAddr, usize>,
}

impl ConnectionLimits {
    pub fn new(max_total: usize, max_per_network: usize) -> Arc<Self> {
        Arc::new(Self { max_total, max_per_network, open: Mutex::default() })
    }

    pub fn open_connections(&self) -> usize {
        self.lock().total
    }

    pub fn admit(self: &Arc<Self>, client: IpAddr) -> Option<ConnectionPermit> {
        let network = client_network(client);
        let mut open = self.lock();
        let from_network = open.per_network.get(&network).copied().unwrap_or(0);
        if open.total >= self.max_total || from_network >= self.max_per_network {
            return None;
        }

        open.total += 1;
        open.per_network.insert(network, from_network + 1);
        Some(ConnectionPermit { limits: Arc::clone(self), network })
    }

    fn lock(&self) -> MutexGuard<'_, OpenConnections> {
        self.open.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[must_use = "the connection stops counting when its permit is dropped"]
pub struct ConnectionPermit {
    limits: Arc<ConnectionLimits>,
    network: IpAddr,
}

impl Drop for ConnectionPermit {
    fn drop(&mut self) {
        let mut open = self.limits.lock();
        open.total -= 1;
        if let Some(from_network) = open.per_network.get_mut(&self.network) {
            *from_network -= 1;
            if *from_network == 0 {
                open.per_network.remove(&self.network);
            }
        }
    }
}
