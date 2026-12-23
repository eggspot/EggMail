use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use bytes::Bytes;

pub const KEY_LENGTH: usize = 32;
const FORMAT: &[u8] = b"EGGOBJ1\0";
const KEY_ID_LENGTH: usize = size_of::<i64>();

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnreadableObject {
    UnknownKey(i64),
    Damaged,
}

impl fmt::Display for UnreadableObject {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownKey(id) => write!(f, "the object was sealed with key {id}, which this server does not have"),
            Self::Damaged => f.write_str("the object is damaged or is not the one that was asked for"),
        }
    }
}

impl Error for UnreadableObject {}

pub struct ObjectSealer {
    keys: BTreeMap<i64, RandomizedNonceKey>,
}

impl ObjectSealer {
    pub fn new<'k>(keys: impl IntoIterator<Item = (i64, &'k [u8])>) -> Option<Self> {
        let keys: Option<BTreeMap<_, _>> = keys
            .into_iter()
            .map(|(id, key)| Some((id, RandomizedNonceKey::new(&AES_256_GCM, key).ok()?)))
            .collect();
        keys.filter(|keys| !keys.is_empty()).map(|keys| Self { keys })
    }

    pub fn newest_key(&self) -> i64 {
        *self.keys.last_key_value().expect("a sealer has a key").0
    }

    pub fn seal(&self, object_key: &str, content: &[u8]) -> Vec<u8> {
        let (id, key) = self.keys.last_key_value().expect("a sealer has a key");
        let mut sealed = Vec::with_capacity(content.len() + AES_256_GCM.tag_len());
        sealed.extend_from_slice(content);
        let nonce = key
            .seal_in_place_append_tag(Aad::from(associated_data(*id, object_key)), &mut sealed)
            .expect("a message is far below the limit of the cipher");
        [FORMAT, &id.to_be_bytes(), nonce.as_ref().as_slice(), &sealed].concat()
    }

    pub fn open(&self, object_key: &str, sealed: &[u8]) -> Result<Bytes, UnreadableObject> {
        let parts = sealed.strip_prefix(FORMAT).and_then(|rest| {
            let (id, rest) = rest.split_first_chunk::<KEY_ID_LENGTH>()?;
            let (nonce, content) = rest.split_first_chunk::<NONCE_LEN>()?;
            Some((i64::from_be_bytes(*id), *nonce, content))
        });
        let (id, nonce, content) = parts.ok_or(UnreadableObject::Damaged)?;
        let key = self.keys.get(&id).ok_or(UnreadableObject::UnknownKey(id))?;
        let mut opened = content.to_vec();
        let associated = Aad::from(associated_data(id, object_key));
        let length = key
            .open_in_place(Nonce::assume_unique_for_key(nonce), associated, &mut opened)
            .map_err(|_| UnreadableObject::Damaged)?
            .len();
        opened.truncate(length);
        Ok(opened.into())
    }
}

fn associated_data(key_id: i64, object_key: &str) -> Vec<u8> {
    [&key_id.to_be_bytes(), object_key.as_bytes()].concat()
}
