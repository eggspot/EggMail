use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::hmac;
use eggmail_core::{host_names, ids};
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

use crate::base32;
use crate::key_ring::{KeyRing, RingKey, has_mac};

pub const PREFIX: &str = "b+";

const EPOCH: OffsetDateTime = datetime!(2024-01-01 00:00 UTC);
const CLOCK_TOLERANCE: time::Duration = time::Duration::HOUR;

const UNBOUND_VERSION: u8 = 1;
const UNBOUND_PAYLOAD_LENGTH: usize = 28;
const UNBOUND_LENGTH: usize = UNBOUND_PAYLOAD_LENGTH + 8;
const UNBOUND_CHARACTERS: usize = base32::encoded_length(UNBOUND_LENGTH);

const BOUND_VERSION: u8 = 2;
const BOUND_PAYLOAD_LENGTH: usize = UNBOUND_PAYLOAD_LENGTH + 4;
const BOUND_LENGTH: usize = BOUND_PAYLOAD_LENGTH + 6;
const BOUND_CHARACTERS: usize = base32::encoded_length(BOUND_LENGTH);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BounceToken {
    pub tenant_id: Uuid,
    pub domain_id_prefix: u64,
    pub issued_at: OffsetDateTime,
    pub key_id: u8,
    pub destination_tag: Option<u32>,
}

impl BounceToken {
    pub fn is_for_domain(&self, domain_id: Uuid) -> bool {
        ids::prefix64(domain_id) == self.domain_id_prefix
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DestinationCheck {
    Unbound,
    Match,
    Mismatch,
}

#[derive(Debug, Clone)]
pub struct BounceTokens {
    ring: Arc<KeyRing>,
}

impl BounceTokens {
    pub fn new(ring: Arc<KeyRing>) -> Self {
        Self { ring }
    }

    pub fn active_key_id(&self) -> u8 {
        self.ring.active_id()
    }

    pub fn hour_stamp(now: OffsetDateTime) -> i64 {
        (now - EPOCH).whole_hours()
    }

    pub fn max_address_length(host: &str) -> usize {
        PREFIX.len() + BOUND_CHARACTERS + 1 + host.len()
    }

    pub fn local_part(
        &self,
        tenant_id: Uuid,
        domain_id: Uuid,
        now: OffsetDateTime,
        destination_domain: Option<&str>,
    ) -> String {
        let keys = self.ring.current();
        let key = keys.active();
        let destination = destination_domain.filter(|domain| !domain.trim().is_empty());
        let (version, length) = match destination {
            Some(_) => (BOUND_VERSION, BOUND_LENGTH),
            None => (UNBOUND_VERSION, UNBOUND_LENGTH),
        };
        let mut data = Vec::with_capacity(length);
        data.push((version << 4) | key.id);
        data.extend_from_slice(tenant_id.as_bytes());
        data.extend_from_slice(&ids::prefix64(domain_id).to_be_bytes());
        data.extend_from_slice(&Self::hour_stamp(now).to_be_bytes()[5..]);
        if let Some(domain) = destination {
            data.extend_from_slice(&destination_tag(key, domain).to_be_bytes());
        }

        let mac = hmac::sign(&key.bounce_tokens, &data);
        data.extend_from_slice(&mac.as_ref()[..length - data.len()]);
        format!("{PREFIX}{}", base32::encode(&data))
    }

    pub fn address(
        &self,
        tenant_id: Uuid,
        domain_id: Uuid,
        bounce_domain: &str,
        now: OffsetDateTime,
        destination_domain: Option<&str>,
    ) -> String {
        format!("{}@{bounce_domain}", self.local_part(tenant_id, domain_id, now, destination_domain))
    }

    pub fn decode(&self, local_part: &str, now: OffsetDateTime, max_age: Duration) -> Option<BounceToken> {
        let (prefix, text) = local_part.split_at_checked(PREFIX.len())?;
        if !prefix.eq_ignore_ascii_case(PREFIX) {
            return None;
        }

        let token = match text.len() {
            UNBOUND_CHARACTERS => {
                let data = base32::decode::<UNBOUND_LENGTH>(text)?;
                self.read(&data, UNBOUND_VERSION, UNBOUND_PAYLOAD_LENGTH)?
            }
            BOUND_CHARACTERS => {
                let data = base32::decode::<BOUND_LENGTH>(text)?;
                self.read(&data, BOUND_VERSION, BOUND_PAYLOAD_LENGTH)?
            }
            _ => return None,
        };
        let is_current = token.issued_at <= now + CLOCK_TOLERANCE && now - token.issued_at <= max_age;
        is_current.then_some(token)
    }

    pub fn check_destination(&self, token: &BounceToken, recipient_domain: &str) -> DestinationCheck {
        let Some(tag) = token.destination_tag else {
            return DestinationCheck::Unbound;
        };
        let keys = self.ring.current();
        match keys.key(token.key_id) {
            Some(key) if destination_tag(key, recipient_domain) == tag => DestinationCheck::Match,
            _ => DestinationCheck::Mismatch,
        }
    }

    fn read(&self, data: &[u8], version: u8, payload_length: usize) -> Option<BounceToken> {
        let (payload, mac) = data.split_at(payload_length);
        let (header, rest) = payload.split_first()?;
        if header >> 4 != version {
            return None;
        }

        let key_id = header & 0x0F;
        let keys = self.ring.current();
        if !has_mac(&keys.key(key_id)?.bounce_tokens, payload, mac) {
            return None;
        }

        let (tenant_id, rest) = rest.split_first_chunk::<16>()?;
        let (domain_id_prefix, rest) = rest.split_first_chunk::<8>()?;
        let (hours, rest) = rest.split_first_chunk::<3>()?;
        let hours = u32::from_be_bytes([0, hours[0], hours[1], hours[2]]);
        Some(BounceToken {
            tenant_id: Uuid::from_bytes(*tenant_id),
            domain_id_prefix: u64::from_be_bytes(*domain_id_prefix),
            issued_at: EPOCH + time::Duration::hours(i64::from(hours)),
            key_id,
            destination_tag: rest.first_chunk::<4>().map(|tag| u32::from_be_bytes(*tag)),
        })
    }
}

fn destination_tag(key: &RingKey, domain: &str) -> u32 {
    let mut data = b"dst\0".to_vec();
    data.extend_from_slice(normalize_domain(domain).as_bytes());
    let mac = hmac::sign(&key.bounce_tokens, &data);
    mac.as_ref().iter().take(4).fold(0, |tag, byte| (tag << 8) | u32::from(*byte))
}

fn normalize_domain(domain: &str) -> String {
    let domain = domain.trim().trim_end_matches('.');
    host_names::normalize(domain).unwrap_or_else(|| domain.to_lowercase())
}
