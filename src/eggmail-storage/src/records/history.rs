use time::OffsetDateTime;
use uuid::Uuid;

use super::{MessageContent, TlsInfo, stored_enum};
use crate::text::is_storable;

stored_enum!(MessageEventType {
    Queued = 0 => "queued",
    Delivered = 1 => "delivered",
    Deferred = 2 => "deferred",
    Bounced = 3 => "bounced",
    Expired = 4 => "expired",
    Suppressed = 5 => "suppressed",
    Cancelled = 6 => "cancelled",
    Complained = 7 => "complained",
    AbortedBySwitch = 8 => "aborted_by_switch",
    PossibleDuplicate = 9 => "possible_duplicate",
    Opened = 10 => "opened",
});

#[derive(Debug, Clone, PartialEq)]
pub struct MessageEvent {
    pub event_id: Uuid,
    pub message_id: Uuid,
    pub delivery_id: Option<Uuid>,
    pub tenant_id: Uuid,
    pub event_type: MessageEventType,
    pub at: OffsetDateTime,
    pub recipient: Option<String>,
    pub smtp_code: Option<u16>,
    pub enhanced_code: Option<String>,
    pub message: Option<String>,
    pub mx_host: Option<String>,
    pub route: Option<String>,
    pub tls: Option<TlsInfo>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MessageSummary {
    pub message_id: Uuid,
    pub tenant_id: Uuid,
    pub received_at: OffsetDateTime,
    pub subject: Option<String>,
    pub envelope_from: String,
    pub recipient_count: i64,
    pub status: String,
    pub size: i64,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordedContent {
    Available(MessageContent),
    Expired,
    NotRecorded,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MessageDetail {
    pub summary: MessageSummary,
    pub content: RecordedContent,
    pub recipients: Vec<String>,
    pub raw_retained: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MessageQuery {
    pub tenant_id: Option<Uuid>,
    pub recipient: Option<String>,
    pub sender: Option<String>,
    pub subject_contains: Option<String>,
    pub status: Option<String>,
    pub tag: Option<String>,
    pub from: Option<OffsetDateTime>,
    pub to: Option<OffsetDateTime>,
    pub limit: usize,
    pub cursor: Option<String>,
}

impl Default for MessageQuery {
    fn default() -> Self {
        Self {
            tenant_id: None,
            recipient: None,
            sender: None,
            subject_contains: None,
            status: None,
            tag: None,
            from: None,
            to: None,
            limit: 50,
            cursor: None,
        }
    }
}

impl MessageQuery {
    pub fn is_storable(&self) -> bool {
        [&self.recipient, &self.sender, &self.subject_contains, &self.status, &self.tag]
            .into_iter()
            .flatten()
            .all(|text| is_storable(text))
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AttemptWindow {
    pub from: OffsetDateTime,
    pub until: OffsetDateTime,
}

impl AttemptWindow {
    pub fn contains(self, at: OffsetDateTime) -> bool {
        (self.from..self.until).contains(&at)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LateReport {
    pub event_type: MessageEventType,
    pub at: OffsetDateTime,
    pub recipient: Option<String>,
    pub smtp_code: Option<u16>,
    pub enhanced_code: Option<String>,
    pub message: Option<String>,
    pub attempted_within: Option<AttemptWindow>,
    pub sending_domain_id_prefix: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryUsage {
    pub tenant_id: Uuid,
    pub sending_domain_id: Option<Uuid>,
    pub bytes: i64,
}
