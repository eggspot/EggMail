use bytes::Bytes;
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoredBody {
    Inline(Bytes),
    InObjectStorage { object_key: String },
}

impl StoredBody {
    pub(crate) fn new(raw: Vec<u8>, object_key: Option<String>) -> Self {
        match object_key {
            Some(object_key) => Self::InObjectStorage { object_key },
            None => Self::Inline(raw.into()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BodyKind {
    Retained,
    Inbound,
    Mail,
}

impl BodyKind {
    pub const ALL: [Self; 3] = [Self::Retained, Self::Inbound, Self::Mail];

    pub fn name(self) -> &'static str {
        match self {
            Self::Retained => "retained",
            Self::Inbound => "inbound",
            Self::Mail => "mail",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BodyReference {
    Retained { message_id: Uuid },
    Inbound { message_id: Uuid },
    Mail { mailbox_id: Uuid, body_id: Uuid },
}

impl BodyReference {
    pub fn kind(self) -> BodyKind {
        match self {
            Self::Retained { .. } => BodyKind::Retained,
            Self::Inbound { .. } => BodyKind::Inbound,
            Self::Mail { .. } => BodyKind::Mail,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BodyToMove {
    pub reference: BodyReference,
    pub tenant_id: Uuid,
    pub raw: Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectDeletion {
    pub kind: BodyKind,
    pub object_key: String,
    pub attempts: i64,
}
