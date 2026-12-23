use std::fmt::Write;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::BoxFuture;
use eggmail_core::futures::join_all;
use eggmail_dns::{DnsResolver, RecordType};
use tokio::time::timeout;

use super::metrics;
use crate::settings::inbound::MAX_BLOCKLIST_ZONES;

pub struct Blocklist {
    dns: Arc<dyn DnsResolver>,
    zones: Vec<String>,
    timeout: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listing {
    Listed,
    NotListed,
    Unknown,
}

impl Listing {
    fn result(self) -> &'static str {
        match self {
            Self::Listed => "hit",
            Self::NotListed => "miss",
            Self::Unknown => "error",
        }
    }
}

impl Blocklist {
    pub fn new(dns: Arc<dyn DnsResolver>, zones: &[String], timeout: Duration) -> Self {
        let mut usable: Vec<String> = Vec::new();
        for zone in zones.iter().map(|zone| zone.trim().trim_matches('.').to_lowercase()) {
            if !zone.is_empty() && !usable.contains(&zone) && usable.len() < MAX_BLOCKLIST_ZONES {
                usable.push(zone);
            }
        }

        Self { dns, zones: usable, timeout }
    }

    pub fn is_enabled(&self) -> bool {
        !self.zones.is_empty()
    }

    pub async fn zone_listing(&self, client: IpAddr) -> Option<&str> {
        let reversed = reversed_address(client);
        let look_up =
            |zone: &String| -> BoxFuture<'_, Listing> { Box::pin(self.look_up(format!("{reversed}.{zone}"))) };
        let listings = join_all(self.zones.iter().map(look_up)).await;
        for listing in &listings {
            metrics::BLOCKLIST_LOOKUPS.add_for(&[listing.result()], 1);
        }

        let first = listings.iter().position(|listing| *listing == Listing::Listed)?;
        Some(&self.zones[first])
    }

    async fn look_up(&self, name: String) -> Listing {
        let Ok(Ok(response)) = timeout(self.timeout, self.dns.query(&name, RecordType::A)).await else {
            return Listing::Unknown;
        };
        if response.is_missing_name() {
            return Listing::NotListed;
        }
        if !response.is_success() {
            return Listing::Unknown;
        }

        let mut listing = Listing::NotListed;
        for address in response.answers.iter().filter_map(|answer| answer.address()) {
            if !is_listing_answer(address) {
                return Listing::Unknown;
            }

            listing = Listing::Listed;
        }

        listing
    }
}

fn is_listing_answer(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            let octets = address.octets();
            octets[0] == 127 && octets[1..3] != [255, 255]
        }
        IpAddr::V6(_) => false,
    }
}

pub fn reversed_address(address: IpAddr) -> String {
    let mut reversed = String::with_capacity(64);
    match address.to_canonical() {
        IpAddr::V4(address) => {
            for octet in address.octets().iter().rev() {
                let _ = write!(reversed, "{octet}.");
            }
        }
        IpAddr::V6(address) => {
            for octet in address.octets().iter().rev() {
                let _ = write!(reversed, "{:x}.{:x}.", octet & 0xF, octet >> 4);
            }
        }
    }

    reversed.pop();
    reversed
}
