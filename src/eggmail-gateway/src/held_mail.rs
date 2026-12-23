use eggmail_http_client::Bytes;
use memchr::memchr;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use time::OffsetDateTime;
use uuid::Uuid;

const END_OF_ENVELOPE: u8 = b'\n';

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldEnvelope {
    #[serde(with = "uuid::serde::simple")]
    pub id: Uuid,
    pub recipient: String,
    pub sender: String,
    #[serde(with = "time::serde::rfc3339")]
    pub received_at: OffsetDateTime,
    pub is_spam: bool,
    #[serde(default)]
    pub verdict: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldMail {
    pub envelope: HeldEnvelope,
    pub raw: Bytes,
}

impl HeldMail {
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut bytes = serde_json::to_vec(&self.envelope).expect("an envelope holds only text, times and flags");
        bytes.reserve_exact(1 + self.raw.len());
        bytes.push(END_OF_ENVELOPE);
        bytes.extend_from_slice(&self.raw);
        bytes
    }

    pub fn parse(bytes: &Bytes) -> Option<Self> {
        let end = memchr(END_OF_ENVELOPE, bytes)?;
        let envelope = serde_json::from_slice(&bytes[..end]).ok()?;
        Some(Self { envelope, raw: bytes.slice(end + 1..) })
    }
}
