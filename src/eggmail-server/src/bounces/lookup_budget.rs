use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, PoisonError};

use eggmail_core::clock::Clock;
use eggmail_core::connection_limits::client_network;

pub const PER_CLIENT_AND_SECOND: u32 = 10;
pub const PER_SECOND: u32 = 200;
pub const MAX_TRACKED_CLIENTS: usize = 4096;

pub struct LookupBudget {
    clock: Arc<dyn Clock>,
    spent: Mutex<Spent>,
}

#[derive(Default)]
struct Spent {
    in_process: Usage,
    by_client: HashMap<IpAddr, Usage>,
}

#[derive(Clone, Copy, Default)]
struct Usage {
    second: u64,
    lookups: u32,
}

impl Usage {
    fn in_second(self, second: u64) -> u32 {
        if self.second == second { self.lookups } else { 0 }
    }
}

impl LookupBudget {
    pub fn new(clock: Arc<dyn Clock>) -> Self {
        Self { clock, spent: Mutex::default() }
    }

    pub fn try_spend(&self, client: IpAddr) -> bool {
        let second = self.clock.monotonic().as_secs();
        self.spent.lock().unwrap_or_else(PoisonError::into_inner).try_spend(client_network(client), second)
    }

    pub fn tracked_clients(&self) -> usize {
        self.spent.lock().unwrap_or_else(PoisonError::into_inner).by_client.len()
    }
}

impl Spent {
    fn try_spend(&mut self, client: IpAddr, second: u64) -> bool {
        let by_client = self.by_client.get(&client).map_or(0, |usage| usage.in_second(second));
        let in_process = self.in_process.in_second(second);
        if by_client >= PER_CLIENT_AND_SECOND || in_process >= PER_SECOND || !self.has_room_for(client, second) {
            return false;
        }

        self.in_process = Usage { second, lookups: in_process + 1 };
        self.by_client.insert(client, Usage { second, lookups: by_client + 1 });
        true
    }

    fn has_room_for(&mut self, client: IpAddr, second: u64) -> bool {
        if self.by_client.len() < MAX_TRACKED_CLIENTS || self.by_client.contains_key(&client) {
            return true;
        }

        self.by_client.retain(|_, usage| usage.second == second);
        self.by_client.len() < MAX_TRACKED_CLIENTS
    }
}
