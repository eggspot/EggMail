use std::error::Error;
use std::fmt;
use std::sync::Arc;

use bytes::Bytes;
use eggmail_storage::records::StoredBody;

use crate::object_storage::ObjectStorage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyUnavailable {
    Missing,
    Unreachable,
}

impl fmt::Display for BodyUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "the stored message is not in the object storage",
            Self::Unreachable => "the object storage that holds the message cannot be reached",
        })
    }
}

impl Error for BodyUnavailable {}

#[derive(Clone, Default)]
pub struct StoredBodies {
    objects: Option<Arc<ObjectStorage>>,
}

impl StoredBodies {
    pub fn new(objects: Option<Arc<ObjectStorage>>) -> Self {
        Self { objects }
    }

    pub async fn read(&self, body: StoredBody) -> Result<Bytes, BodyUnavailable> {
        match (body, &self.objects) {
            (StoredBody::Inline(raw), _) => Ok(raw),
            (StoredBody::InObjectStorage { object_key }, Some(objects)) => objects.read(&object_key).await,
            (StoredBody::InObjectStorage { .. }, None) => Err(BodyUnavailable::Unreachable),
        }
    }
}
