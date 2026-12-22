use std::error::Error;
use std::fmt;

use crate::tag_list::{InvalidTagList, TagList};
use crate::tag_values::{base64, colon_list, lowercase};

pub const MAX_RECORD_LENGTH: usize = 8192;
pub const MAX_PUBLIC_KEY_LENGTH: usize = 1024;
const MAX_TAGS: usize = 24;
const MAX_KEY_TYPE_LENGTH: usize = 32;
const MAX_LIST_LENGTH: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyRecord {
    pub key_type: String,
    pub public_key: Vec<u8>,
    pub hash_algorithms: Option<Vec<String>>,
    pub service_types: Option<Vec<String>>,
    pub flags: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidKeyRecord {
    TooLong,
    MalformedTags(InvalidTagList),
    UnsupportedVersion,
    InvalidKeyType,
    MissingPublicKey,
    InvalidPublicKey,
}

impl KeyRecord {
    pub fn parse(text: &str) -> Result<Self, InvalidKeyRecord> {
        if text.len() > MAX_RECORD_LENGTH {
            return Err(InvalidKeyRecord::TooLong);
        }

        let tags = TagList::parse(text.as_bytes(), 0, MAX_TAGS).map_err(InvalidKeyRecord::MalformedTags)?;
        if tags.value("v").is_some_and(|version| version != b"DKIM1") {
            return Err(InvalidKeyRecord::UnsupportedVersion);
        }

        let key_type = tags.value("k").unwrap_or(b"rsa");
        if key_type.is_empty() || key_type.len() > MAX_KEY_TYPE_LENGTH {
            return Err(InvalidKeyRecord::InvalidKeyType);
        }

        let public_key = tags.value("p").ok_or(InvalidKeyRecord::MissingPublicKey)?;
        Ok(Self {
            key_type: lowercase(key_type),
            public_key: base64(public_key, MAX_PUBLIC_KEY_LENGTH).ok_or(InvalidKeyRecord::InvalidPublicKey)?,
            hash_algorithms: tags.value("h").and_then(names),
            service_types: tags.value("s").and_then(names),
            flags: tags.value("t").and_then(names).unwrap_or_default(),
        })
    }

    pub fn is_revoked(&self) -> bool {
        self.public_key.is_empty()
    }

    pub fn is_testing(&self) -> bool {
        self.has_flag("y")
    }

    pub fn requires_exact_identity(&self) -> bool {
        self.has_flag("s")
    }

    pub fn allows_sha256(&self) -> bool {
        self.hash_algorithms.as_ref().is_none_or(|names| names.iter().any(|name| name == "sha256"))
    }

    pub fn allows_email(&self) -> bool {
        self.service_types.as_ref().is_none_or(|names| names.iter().any(|name| name == "*" || name == "email"))
    }

    fn has_flag(&self, flag: &str) -> bool {
        self.flags.iter().any(|known| known == flag)
    }
}

fn names(value: &[u8]) -> Option<Vec<String>> {
    if value.len() > MAX_LIST_LENGTH {
        return Some(Vec::new());
    }

    let names: Vec<String> = colon_list(value).map(lowercase).collect();
    (!names.is_empty()).then_some(names)
}

impl fmt::Display for InvalidKeyRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong => f.write_str("key record too long"),
            Self::MalformedTags(error) => error.fmt(f),
            Self::UnsupportedVersion => f.write_str("unsupported key record version"),
            Self::InvalidKeyType => f.write_str("invalid k= tag"),
            Self::MissingPublicKey => f.write_str("missing p= tag"),
            Self::InvalidPublicKey => f.write_str("invalid p= tag (bad base64 or key too large)"),
        }
    }
}

impl Error for InvalidKeyRecord {}
