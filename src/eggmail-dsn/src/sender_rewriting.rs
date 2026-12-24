use std::error::Error;
use std::fmt;
use std::sync::Arc;

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::hmac;
use eggmail_core::hex;
use time::OffsetDateTime;

use crate::base32;
use crate::key_ring::KeyRing;

pub const PREFIX: &str = "SRS0=";
pub const MAX_LOCAL_PART_LENGTH: usize = 64;
pub const DEFAULT_MAX_AGE_DAYS: u16 = 21;

const REWRITTEN_AGAIN_PREFIX: &str = "SRS1=";
const MAX_CONFIGURED_AGE_DAYS: u16 = 500;
const MAX_VERIFIED_AGE_DAYS: u16 = 1000;
const MAC_LENGTH: usize = 5;
const SECONDS_PER_DAY: i64 = 86_400;
const DAY_COUNTER_SIZE: usize = 1024;
const SHORTENED_DOMAIN: &str = "x";
const SHORTENED_DIGEST_LENGTH: usize = 32;

#[derive(Debug, Clone)]
pub struct SenderRewriter {
    ring: Arc<KeyRing>,
    max_age_days: u16,
}

impl SenderRewriter {
    pub fn new(ring: Arc<KeyRing>, max_age_days: u16) -> Result<Self, InvalidMaxAge> {
        if !(1..=MAX_CONFIGURED_AGE_DAYS).contains(&max_age_days) {
            return Err(InvalidMaxAge);
        }

        Ok(Self { ring, max_age_days })
    }

    pub fn local_part(&self, original_domain: &str, original_local_part: &str, now: OffsetDateTime) -> String {
        let domain = original_domain.trim().trim_end_matches('.').to_lowercase();
        let local = original_local_part.to_lowercase();
        let day = encode_day(day_counter(now));
        if is_plain(&domain, &local) {
            let rewritten = self.sign(&day, &domain, &local);
            if rewritten.len() <= MAX_LOCAL_PART_LENGTH {
                return rewritten;
            }
        }

        let mut shortened = hex::encode(digest(&SHA256, format!("{domain}={local}").as_bytes()).as_ref());
        shortened.truncate(SHORTENED_DIGEST_LENGTH);
        self.sign(&day, SHORTENED_DOMAIN, &shortened)
    }

    pub fn address(
        &self,
        original_domain: &str,
        original_local_part: &str,
        forwarding_domain: &str,
        now: OffsetDateTime,
    ) -> String {
        format!("{}@{forwarding_domain}", self.local_part(original_domain, original_local_part, now))
    }

    pub fn verify(&self, local_part: &str, now: OffsetDateTime) -> bool {
        self.verify_within(local_part, now, self.max_age_days)
    }

    pub fn verify_within(&self, local_part: &str, now: OffsetDateTime, max_age_days: u16) -> bool {
        (1..=MAX_VERIFIED_AGE_DAYS).contains(&max_age_days)
            && self.verified_age(local_part, now).is_some_and(|age_days| age_days < usize::from(max_age_days))
    }

    fn sign(&self, day: &str, domain: &str, local: &str) -> String {
        let signed_text = format!("{day}={domain}={local}");
        let mac = hmac::sign(&self.ring.current().active().sender_rewriting, signed_text.as_bytes());
        format!("{PREFIX}{}={signed_text}", base32::encode(&mac.as_ref()[..MAC_LENGTH]))
    }

    fn verified_age(&self, local_part: &str, now: OffsetDateTime) -> Option<usize> {
        if local_part.len() > MAX_LOCAL_PART_LENGTH || !local_part.is_ascii() || !has_prefix(local_part, PREFIX) {
            return None;
        }

        let (mac, signed_text) = local_part[PREFIX.len()..].split_once('=')?;
        let mac = base32::decode::<MAC_LENGTH>(mac)?;
        let mut fields = signed_text.splitn(3, '=');
        let day = decode_day(fields.next()?)?;
        let has_domain = fields.next().is_some_and(|domain| !domain.is_empty());
        let has_local_part = fields.next().is_some_and(|local| !local.is_empty());
        if !has_domain || !has_local_part {
            return None;
        }

        let signed_text = signed_text.to_ascii_lowercase();
        let is_ours = self.ring.current().any_key_signed(|key| &key.sender_rewriting, signed_text.as_bytes(), &mac);
        is_ours.then(|| (day_counter(now) + DAY_COUNTER_SIZE - day) % DAY_COUNTER_SIZE)
    }
}

pub fn is_rewritten(local_part: &str) -> bool {
    has_prefix(local_part, PREFIX) || has_prefix(local_part, REWRITTEN_AGAIN_PREFIX)
}

fn has_prefix(local_part: &str, prefix: &str) -> bool {
    local_part.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix))
}

fn is_plain(domain: &str, local: &str) -> bool {
    let has_empty_label = |text: &str| text.contains("..");
    !domain.is_empty()
        && !local.is_empty()
        && !has_empty_label(domain)
        && !has_empty_label(local)
        && !local.starts_with('.')
        && !local.ends_with('.')
        && domain.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'-'))
        && local.bytes().all(|byte| matches!(byte, b'a'..=b'z' | b'0'..=b'9' | b'.' | b'_' | b'+' | b'-'))
}

fn day_counter(now: OffsetDateTime) -> usize {
    let day = now.unix_timestamp().div_euclid(SECONDS_PER_DAY);
    usize::try_from(day.rem_euclid(DAY_COUNTER_SIZE as i64)).unwrap_or_default()
}

fn encode_day(day: usize) -> String {
    [base32::character(day >> 5), base32::character(day)].into_iter().collect()
}

fn decode_day(text: &str) -> Option<usize> {
    let &[high, low] = text.as_bytes() else {
        return None;
    };
    usize::try_from((base32::value(high)? << 5) | base32::value(low)?).ok()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidMaxAge;

impl fmt::Display for InvalidMaxAge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "The age must be between 1 and {MAX_CONFIGURED_AGE_DAYS} days.")
    }
}

impl Error for InvalidMaxAge {}
