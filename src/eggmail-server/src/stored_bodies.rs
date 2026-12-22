use std::error::Error;
use std::fmt;

use bytes::Bytes;
use eggmail_storage::records::StoredBody;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyUnavailable {
    Missing,
}

impl fmt::Display for BodyUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing => f.write_str("the stored message is not in the object storage"),
        }
    }
}

impl Error for BodyUnavailable {}

#[derive(Debug, Clone, Default)]
pub struct StoredBodies;

impl StoredBodies {
    pub async fn read(&self, body: StoredBody) -> Result<Bytes, BodyUnavailable> {
        match body {
            StoredBody::Inline(raw) => Ok(raw),
            StoredBody::InObjectStorage { .. } => Err(BodyUnavailable::Missing),
        }
    }
}
