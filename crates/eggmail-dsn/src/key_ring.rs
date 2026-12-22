use std::error::Error;
use std::fmt;
use std::sync::{Arc, PoisonError, RwLock};

use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::hkdf::{HKDF_SHA256, Salt};
use aws_lc_rs::hmac::{self, HMAC_SHA256};
use aws_lc_rs::rand;

const KEY_LENGTH: usize = 32;
const MIN_KEY_LENGTH: usize = 16;
const MAX_KEY_ID: u8 = 15;
const SENDER_REWRITING_PURPOSE: &[u8] = b"EggMail.Srs.v1";
const FORWARD_HOPS_PURPOSE: &[u8] = b"EggMail.Hops.v1";

pub struct KeyRing {
    current: RwLock<Arc<KeySet>>,
}

impl KeyRing {
    pub fn new(keys: &[(u8, Vec<u8>)], active_id: u8) -> Result<Self, InvalidKeyRing> {
        Ok(Self { current: RwLock::new(Arc::new(KeySet::new(keys, active_id)?)) })
    }

    pub fn generate_key() -> Vec<u8> {
        let mut key = vec![0; KEY_LENGTH];
        rand::fill(&mut key).expect("the operating system provides random bytes");
        key
    }

    pub fn replace(&self, keys: &[(u8, Vec<u8>)], active_id: u8) -> Result<(), InvalidKeyRing> {
        let replacement = Arc::new(KeySet::new(keys, active_id)?);
        *self.current.write().unwrap_or_else(PoisonError::into_inner) = replacement;
        Ok(())
    }

    pub fn active_id(&self) -> u8 {
        self.current().active().id
    }

    pub fn key_ids(&self) -> Vec<u8> {
        self.current().keys.iter().map(|key| key.id).collect()
    }

    pub(crate) fn current(&self) -> Arc<KeySet> {
        Arc::clone(&self.current.read().unwrap_or_else(PoisonError::into_inner))
    }
}

impl fmt::Debug for KeyRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("KeyRing")
            .field("active_id", &self.active_id())
            .field("key_ids", &self.key_ids())
            .finish_non_exhaustive()
    }
}

pub(crate) struct KeySet {
    keys: Vec<RingKey>,
    active_index: usize,
}

impl KeySet {
    fn new(keys: &[(u8, Vec<u8>)], active_id: u8) -> Result<Self, InvalidKeyRing> {
        let mut ring_keys: Vec<RingKey> = Vec::with_capacity(keys.len());
        for (id, secret) in keys {
            if *id > MAX_KEY_ID {
                return Err(InvalidKeyRing::IdOutOfRange(*id));
            }

            if secret.len() < MIN_KEY_LENGTH {
                return Err(InvalidKeyRing::KeyTooShort(*id));
            }

            if ring_keys.iter().any(|key| key.id == *id) {
                return Err(InvalidKeyRing::RepeatedId(*id));
            }

            ring_keys.push(RingKey::new(*id, secret));
        }

        let active_index =
            ring_keys.iter().position(|key| key.id == active_id).ok_or(InvalidKeyRing::NoActiveKey(active_id))?;
        Ok(Self { keys: ring_keys, active_index })
    }

    pub(crate) fn active(&self) -> &RingKey {
        &self.keys[self.active_index]
    }

    pub(crate) fn key(&self, id: u8) -> Option<&RingKey> {
        self.keys.iter().find(|key| key.id == id)
    }

    pub(crate) fn any_key_signed(&self, purpose_key: fn(&RingKey) -> &hmac::Key, data: &[u8], mac: &[u8]) -> bool {
        self.keys.iter().fold(false, |is_signed, key| is_signed | has_mac(purpose_key(key), data, mac))
    }
}

pub(crate) struct RingKey {
    pub(crate) id: u8,
    pub(crate) bounce_tokens: hmac::Key,
    pub(crate) sender_rewriting: hmac::Key,
    pub(crate) forward_hops: hmac::Key,
}

impl RingKey {
    fn new(id: u8, secret: &[u8]) -> Self {
        Self {
            id,
            bounce_tokens: hmac::Key::new(HMAC_SHA256, secret),
            sender_rewriting: derive_key(secret, SENDER_REWRITING_PURPOSE),
            forward_hops: derive_key(secret, FORWARD_HOPS_PURPOSE),
        }
    }
}

fn derive_key(secret: &[u8], purpose: &[u8]) -> hmac::Key {
    let extracted = Salt::new(HKDF_SHA256, &[]).extract(secret);
    let info = [purpose];
    let expanded = extracted.expand(&info, HMAC_SHA256).expect("one hash length is always available from HKDF");
    hmac::Key::from(expanded)
}

pub(crate) fn has_mac(key: &hmac::Key, data: &[u8], truncated_mac: &[u8]) -> bool {
    let expected = hmac::sign(key, data);
    expected
        .as_ref()
        .get(..truncated_mac.len())
        .is_some_and(|expected| verify_slices_are_equal(expected, truncated_mac).is_ok())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidKeyRing {
    NoActiveKey(u8),
    IdOutOfRange(u8),
    KeyTooShort(u8),
    RepeatedId(u8),
}

impl fmt::Display for InvalidKeyRing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoActiveKey(id) => write!(f, "The ring has no key with the active id {id}."),
            Self::IdOutOfRange(id) => write!(f, "Key id {id} is above {MAX_KEY_ID}."),
            Self::KeyTooShort(id) => write!(f, "Key {id} is shorter than {MIN_KEY_LENGTH} bytes."),
            Self::RepeatedId(id) => write!(f, "Key id {id} is used twice."),
        }
    }
}

impl Error for InvalidKeyRing {}
