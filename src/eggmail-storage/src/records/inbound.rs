use std::collections::HashMap;
use std::fmt::Write as _;

use aws_lc_rs::digest;
use bytes::Bytes;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{DomainStatus, StoredBody, stored_enum};

stored_enum!(InboundDmarcAction {
    RecordOnly = 0 => "record_only",
    Flag = 1 => "flag",
    Reject = 2 => "reject",
});

stored_enum!(InboundDmarcDisposition {
    None = 0 => "none",
    Flagged = 1 => "flagged",
});

stored_enum!(InboundVerdict {
    None = 0 => "none",
    Pass = 1 => "pass",
    Fail = 2 => "fail",
    SoftFail = 3 => "softfail",
    Neutral = 4 => "neutral",
    TempError = 5 => "temperror",
    PermError = 6 => "permerror",
    Policy = 7 => "policy",
});

stored_enum!(InboundActionKind {
    Webhook = 0 => "webhook",
    Forward = 1 => "forward",
    Store = 2 => "store",
    Discard = 3 => "discard",
    Gateway = 4 => "gateway",
    Quarantine = 5 => "quarantine",
});

impl InboundActionKind {
    pub fn needs_delivery(self) -> bool {
        matches!(self, Self::Webhook | Self::Forward | Self::Gateway)
    }

    pub fn initial_state(self) -> InboundActionState {
        if self.needs_delivery() { InboundActionState::Pending } else { InboundActionState::Done }
    }

    pub fn stores_body(self) -> bool {
        self != Self::Discard
    }
}

stored_enum!(InboundWebhookFormat {
    Json = 0 => "json",
    RawMime = 1 => "raw_mime",
});

stored_enum!(InboundMatchKind {
    CatchAll = 0 => "catch_all",
    Address = 1 => "address",
    Wildcard = 2 => "wildcard",
});

stored_enum!(InboundActionState {
    Pending = 0 => "pending",
    Done = 1 => "done",
    Failed = 2 => "failed",
});

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundAuthResults {
    pub spf: InboundVerdict,
    pub spf_domain: Option<String>,
    pub spf_helo: InboundVerdict,
    pub dkim: InboundVerdict,
    pub dkim_domain: Option<String>,
    pub dmarc: InboundVerdict,
    pub dmarc_policy: Option<String>,
    pub arc: InboundVerdict,
}

impl InboundAuthResults {
    pub const NOT_CHECKED: Self = Self {
        spf: InboundVerdict::None,
        spf_domain: None,
        spf_helo: InboundVerdict::None,
        dkim: InboundVerdict::None,
        dkim_domain: None,
        dmarc: InboundVerdict::None,
        dmarc_policy: None,
        arc: InboundVerdict::None,
    };
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundDomainSettings {
    pub domain_id: Uuid,
    pub tenant_id: Uuid,
    pub enabled: bool,
    pub dmarc_action: InboundDmarcAction,
    pub max_message_bytes: Option<i64>,
    pub max_messages_per_minute: Option<i64>,
    pub max_messages_per_minute_per_remote: Option<i64>,
    pub max_stored_bytes: Option<i64>,
    pub retention_days: Option<i64>,
    pub updated_at: OffsetDateTime,
}

impl InboundDomainSettings {
    pub fn disabled(domain_id: Uuid, tenant_id: Uuid, now: OffsetDateTime) -> Self {
        Self {
            domain_id,
            tenant_id,
            enabled: false,
            dmarc_action: InboundDmarcAction::RecordOnly,
            max_message_bytes: None,
            max_messages_per_minute: None,
            max_messages_per_minute_per_remote: None,
            max_stored_bytes: None,
            retention_days: None,
            updated_at: now,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundRoute {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub name: String,
    pub order: i64,
    pub enabled: bool,
    pub match_kind: InboundMatchKind,
    pub local_part: Option<String>,
    pub plus_addressing: bool,
    pub action_kind: InboundActionKind,
    pub webhook_endpoint_id: Option<Uuid>,
    pub webhook_format: InboundWebhookFormat,
    pub forward_to: Vec<String>,
    pub created_at: OffsetDateTime,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundDomainConfiguration {
    pub domain_name: String,
    pub domain_id: Uuid,
    pub tenant_id: Uuid,
    pub tenant_enabled: bool,
    pub domain_status: DomainStatus,
    pub has_mailboxes: bool,
    pub has_linked_servers: bool,
    pub settings: InboundDomainSettings,
    pub routes: Vec<InboundRoute>,
}

impl InboundDomainConfiguration {
    pub fn etag(&self) -> String {
        let mut description = format!(
            "{}|{}|{}|{}|{}|{}|{}|{:?}",
            self.domain_name,
            self.domain_id,
            self.tenant_id,
            self.tenant_enabled,
            self.domain_status.number(),
            self.has_mailboxes,
            self.has_linked_servers,
            self.settings
        );
        for route in &self.routes {
            let _ = write!(description, "#{route:?}");
        }

        let digest = digest::digest(&digest::SHA256, description.as_bytes());
        eggmail_core::hex::encode(&digest.as_ref()[..12])
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundMessage {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub domain: String,
    pub received_at: OffsetDateTime,
    pub remote_address: String,
    pub helo: Option<String>,
    pub tls_used: bool,
    pub envelope_from: String,
    pub envelope_to: String,
    pub subject: Option<String>,
    pub size: i64,
    pub auth: InboundAuthResults,
    pub disposition: InboundDmarcDisposition,
    pub route_id: Option<Uuid>,
    pub action_kind: InboundActionKind,
    pub action_state: InboundActionState,
    pub action_attempts: i64,
    pub action_next_attempt_at: Option<OffsetDateTime>,
    pub action_finished_at: Option<OffsetDateTime>,
    pub action_last_error: Option<String>,
    pub action_note: Option<String>,
    pub forward_message_id: Option<Uuid>,
    pub has_raw: bool,
    pub retry_generation: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundMessageDraft {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub domain: String,
    pub received_at: OffsetDateTime,
    pub remote_address: String,
    pub helo: Option<String>,
    pub tls_used: bool,
    pub envelope_from: String,
    pub envelope_to: String,
    pub subject: Option<String>,
    pub auth: InboundAuthResults,
    pub disposition: InboundDmarcDisposition,
    pub route_id: Option<Uuid>,
    pub action_kind: InboundActionKind,
    pub note: Option<String>,
    pub raw: Bytes,
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundMessageQuery {
    pub tenant_id: Uuid,
    pub domain_id: Option<Uuid>,
    pub recipient: Option<String>,
    pub sender: Option<String>,
    pub subject_contains: Option<String>,
    pub route_id: Option<Uuid>,
    pub action_kind: Option<InboundActionKind>,
    pub action_state: Option<InboundActionState>,
    pub dmarc: Option<InboundVerdict>,
    pub dmarc_flagged: Option<bool>,
    pub from: Option<OffsetDateTime>,
    pub to: Option<OffsetDateTime>,
    pub limit: usize,
    pub cursor: Option<String>,
}

impl InboundMessageQuery {
    pub fn of_tenant(tenant_id: Uuid) -> Self {
        Self {
            tenant_id,
            domain_id: None,
            recipient: None,
            sender: None,
            subject_contains: None,
            route_id: None,
            action_kind: None,
            action_state: None,
            dmarc: None,
            dmarc_flagged: None,
            from: None,
            to: None,
            limit: 50,
            cursor: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ClaimedInboundAction {
    pub message: InboundMessage,
    pub raw: Option<StoredBody>,
    pub claim_token: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InboundClaimLimits {
    pub max_per_tenant: Option<usize>,
    pub excluded_tenants: Vec<Uuid>,
    pub slots_in_use: HashMap<Uuid, usize>,
}

impl InboundClaimLimits {
    pub fn allowance_of(&self, tenant_id: Uuid) -> usize {
        self.max_per_tenant
            .map_or(usize::MAX, |max| max.saturating_sub(self.slots_in_use.get(&tenant_id).copied().unwrap_or(0)))
    }

    pub fn is_unrestricted(&self) -> bool {
        self.max_per_tenant.is_none() && self.excluded_tenants.is_empty()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HeldGatewayMail {
    pub link_id: Uuid,
    pub messages: i64,
    pub bytes: i64,
    pub oldest_received_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ForwardBacklog {
    pub tenant_messages: i64,
    pub tenant_bytes: i64,
    pub domain_messages: i64,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum InboundActionProgress {
    Done,
    Failed,
    RetryAt(OffsetDateTime),
}

impl InboundActionProgress {
    pub fn state(self) -> InboundActionState {
        match self {
            Self::Done => InboundActionState::Done,
            Self::Failed => InboundActionState::Failed,
            Self::RetryAt(_) => InboundActionState::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundActionOutcome {
    pub progress: InboundActionProgress,
    pub at: OffsetDateTime,
    pub error: Option<String>,
    pub note: Option<String>,
    pub forward_message_id: Option<Uuid>,
    pub free_body: bool,
    pub claim_token: Option<i64>,
}

impl InboundActionOutcome {
    pub fn new(progress: InboundActionProgress, at: OffsetDateTime) -> Self {
        Self { progress, at, error: None, note: None, forward_message_id: None, free_body: false, claim_token: None }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InboundRetryResult {
    Queued,
    NotFound,
    NotRetryable,
    AlreadyPending,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InboundUsage {
    pub messages: i64,
    pub body_bytes: i64,
    pub pending: i64,
    pub failed: i64,
    pub oldest_pending_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InboundCeilings {
    pub max_message_bytes: i64,
    pub max_messages_per_minute: i64,
    pub max_messages_per_minute_per_remote: i64,
    pub max_stored_bytes_per_domain: i64,
    pub max_stored_bytes_per_tenant: i64,
    pub max_retention_days: i64,
}
