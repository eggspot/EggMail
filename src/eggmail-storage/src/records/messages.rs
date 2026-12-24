use std::collections::HashMap;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::EmailAddress;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use super::{SuppressionReason, WebhookEventDraft, stored_enum};

stored_enum!(MessageSource {
    Smtp = 0 => "smtp",
    Api = 1 => "api",
    Bounce = 2 => "bounce",
    System = 3 => "system",
    Forward = 4 => "forward",
    Mailbox = 5 => "mailbox",
    Gateway = 6 => "gateway",
});

stored_enum!(SentMailState {
    Queued = 0 => "queued",
    Deferred = 1 => "deferred",
    Delivered = 2 => "delivered",
    Failed = 3 => "failed",
    Expired = 4 => "expired",
    Suppressed = 5 => "suppressed",
    Cancelled = 6 => "cancelled",
});

impl SentMailState {
    pub fn is_final(self) -> bool {
        !matches!(self, Self::Queued | Self::Deferred)
    }

    pub fn is_failure(self) -> bool {
        matches!(self, Self::Failed | Self::Expired | Self::Suppressed)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SentMailOutcome {
    pub id: Uuid,
    pub message_id: Uuid,
    pub tenant_id: Uuid,
    pub sender: String,
    pub recipient: Option<String>,
    pub state: SentMailState,
    pub smtp_code: Option<u16>,
    pub enhanced_code: Option<String>,
    pub message: Option<String>,
    pub mx_host: Option<String>,
    pub at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcceptedRecipient {
    pub delivery_id: Uuid,
    pub address: EmailAddress,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MessageContent {
    pub subject: Option<String>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub attachments: Vec<AttachmentInfo>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AttachmentInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IdempotencyKey {
    pub key: String,
    pub fingerprint: Option<String>,
    pub lifetime: Option<Duration>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedIdempotencyKey {
    pub message_id: Uuid,
    pub fingerprint: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcceptedMessage {
    pub message_id: Uuid,
    pub tenant_id: Uuid,
    pub source: MessageSource,
    pub envelope_from: EmailAddress,
    pub recipients: Vec<AcceptedRecipient>,
    pub raw: Bytes,
    pub received_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub idempotency: Option<IdempotencyKey>,
    pub remote_address: Option<String>,
    pub authenticated: Option<String>,
    pub headers_utf8: bool,
    pub content: Option<MessageContent>,
    pub retain_raw: bool,
    pub sending_domain: Option<String>,
    pub sending_domain_id: Option<Uuid>,
    pub message_id_header: Option<String>,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IntakeResult {
    Accepted(Uuid),
    DuplicateIdempotencyKey { message_id: Uuid, fingerprint: Option<String> },
}

impl IntakeResult {
    pub fn message_id(&self) -> Uuid {
        match self {
            Self::Accepted(message_id) | Self::DuplicateIdempotencyKey { message_id, .. } => *message_id,
        }
    }

    pub fn is_accepted(&self) -> bool {
        matches!(self, Self::Accepted(_))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaimedDelivery {
    pub delivery_id: Uuid,
    pub message_id: Uuid,
    pub tenant_id: Uuid,
    pub envelope_from: EmailAddress,
    pub recipient: EmailAddress,
    pub recipient_domain: String,
    pub attempt: i64,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub lease_until: OffsetDateTime,
    pub last_error: Option<String>,
    pub possible_duplicate: bool,
    pub sending_domain: Option<String>,
    pub source: MessageSource,
    pub headers_utf8: bool,
}

#[derive(Debug, Clone)]
pub struct DeliveryShares {
    pub places: usize,
    pub max_share_percent: usize,
    pub running: HashMap<Uuid, usize>,
}

impl DeliveryShares {
    pub fn running_of(&self, tenant_id: Uuid) -> usize {
        self.running.get(&tenant_id).copied().unwrap_or_default()
    }

    pub fn allowance_of(&self, tenant_id: Uuid) -> usize {
        let running = self.running_of(tenant_id);
        let running_of_others = self.running.values().sum::<usize>() - running;
        let left_by_others = self.places.saturating_sub(running_of_others);
        (left_by_others * self.max_share_percent).div_ceil(100).saturating_sub(running)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryOutcome {
    Delivered,
    Deferred { next_attempt_at: OffsetDateTime },
    Held { next_attempt_at: OffsetDateTime },
    Failed,
    Expired,
    Suppressed,
    Cancelled,
    AbortedBySwitch,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TlsInfo {
    pub used: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cipher_suite: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_issuer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub peer_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_errors: Option<String>,
    pub verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_applied: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub policy_id: Option<String>,
    pub start_tls_advertised: bool,
    pub plaintext_fallback: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DeliveryAttempt {
    pub delivery_id: Uuid,
    pub outcome: DeliveryOutcome,
    pub at: OffsetDateTime,
    pub smtp_code: Option<u16>,
    pub enhanced_code: Option<String>,
    pub message: Option<String>,
    pub mx_host: Option<String>,
    pub route: Option<String>,
    pub tls: Option<TlsInfo>,
    pub duration: Duration,
    pub possible_duplicate: bool,
    pub suppress: Option<SuppressionReason>,
    pub webhook_events: Vec<WebhookEventDraft>,
}

impl DeliveryAttempt {
    pub fn new(delivery_id: Uuid, outcome: DeliveryOutcome, at: OffsetDateTime) -> Self {
        Self {
            delivery_id,
            outcome,
            at,
            smtp_code: None,
            enhanced_code: None,
            message: None,
            mx_host: None,
            route: None,
            tls: None,
            duration: Duration::ZERO,
            possible_duplicate: false,
            suppress: None,
            webhook_events: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CancelledDelivery {
    pub delivery_id: Uuid,
    pub message_id: Uuid,
    pub tenant_id: Uuid,
    pub envelope_from: String,
    pub recipient: String,
    pub attempt: i64,
    pub possible_duplicate: bool,
    pub at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CancelResult {
    pub cancelled: Vec<String>,
    pub in_flight: Vec<String>,
    pub transfer_held: Vec<String>,
    pub not_waiting: Vec<String>,
    pub waiting: usize,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct QueueStatistics {
    pub queued: i64,
    pub leased: i64,
    pub deferred: i64,
    pub oldest_due_at: Option<OffsetDateTime>,
    pub spool_bytes: i64,
}
