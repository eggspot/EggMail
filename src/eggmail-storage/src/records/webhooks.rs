use std::time::Duration;

use time::OffsetDateTime;
use uuid::Uuid;

use super::stored_enum;

stored_enum!(WebhookOutboxState {
    Pending = 0 => "pending",
    Delivered = 1 => "delivered",
    Failed = 2 => "failed",
});

#[derive(Debug, Clone, PartialEq)]
pub struct WebhookEventDraft {
    pub event_id: Uuid,
    pub event_type: String,
    pub payload_json: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WebhookOutboxItem {
    pub id: Uuid,
    pub endpoint_id: Uuid,
    pub tenant_id: Uuid,
    pub event_type: String,
    pub event_id: Uuid,
    pub payload_json: String,
    pub attempt: i64,
    pub next_attempt_at: OffsetDateTime,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WebhookAttempt {
    pub outbox_id: Uuid,
    pub at: OffsetDateTime,
    pub status_code: Option<u16>,
    pub duration: Duration,
    pub error_class: Option<String>,
    pub response_snippet: Option<String>,
    pub event_type: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookAttemptResult {
    Delivered,
    Failed,
    RetryAt(OffsetDateTime),
}
