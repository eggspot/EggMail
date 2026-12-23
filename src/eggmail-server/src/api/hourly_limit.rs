#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use super::errors::ApiError;

const HOUR: Duration = Duration::from_hours(1);
const MAX_REMEMBERED_ADDRESSES: usize = 100_000;

pub struct HourlyLimit {
    max_per_network: usize,
    refusal: &'static str,
    taken: Mutex<Taken>,
}

#[derive(Default)]
struct Taken {
    since: Duration,
    counts: HashMap<IpAddr, usize>,
}

impl HourlyLimit {
    pub fn new(max_per_network: usize, refusal: &'static str) -> Self {
        Self { max_per_network, refusal, taken: Mutex::default() }
    }

    pub fn take(&self, address: IpAddr, now: Duration) -> Result<(), ApiError> {
        let mut taken = self.taken.lock().unwrap_or_else(PoisonError::into_inner);
        if taken.counts.is_empty()
            || now.saturating_sub(taken.since) >= HOUR
            || taken.counts.len() >= MAX_REMEMBERED_ADDRESSES
        {
            *taken = Taken { since: now, counts: HashMap::new() };
        }

        let wait = HOUR.saturating_sub(now.saturating_sub(taken.since));
        let count = taken.counts.entry(network_of(address)).or_default();
        if *count >= self.max_per_network {
            return Err(ApiError::rate_limited(self.refusal, wait));
        }

        *count += 1;
        Ok(())
    }
}

fn network_of(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V4(address) => IpAddr::V4(address),
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}
