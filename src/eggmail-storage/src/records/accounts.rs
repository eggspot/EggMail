use time::OffsetDateTime;
use uuid::Uuid;

use super::stored_enum;
use crate::instants;

stored_enum!(MailboxStatus {
    Active = 0 => "active",
    Suspended = 1 => "suspended",
    Deleted = 2 => "deleted",
});

stored_enum!(MailboxPermission {
    Read = 0 => "read",
    Send = 1 => "send",
    Manage = 2 => "manage",
});

impl MailboxPermission {
    pub fn includes(self, needed: Self) -> bool {
        self.number() >= needed.number()
    }
}

stored_enum!(AgentSendMode {
    Never = 0 => "never",
    WithApproval = 1 => "with_approval",
    Direct = 2 => "direct",
});

stored_enum!(AgentRecipientRule {
    Anyone = 0 => "anyone",
    KnownContacts = 1 => "known_contacts",
    List = 2 => "list",
});

stored_enum!(MailImportSource {
    Imap = 0 => "imap",
    Microsoft = 1 => "microsoft",
    File = 2 => "file",
});

stored_enum!(MailImportState {
    Pending = 0 => "pending",
    Running = 1 => "running",
    Completed = 2 => "completed",
    Failed = 3 => "failed",
    Cancelled = 4 => "cancelled",
    Paused = 5 => "paused",
});

impl MailImportState {
    pub fn is_finished(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Mailbox {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub address: String,
    pub display_name: String,
    pub status: MailboxStatus,
    pub quota_bytes: Option<i64>,
    pub daily_send_limit: Option<i64>,
    pub external_id: Option<String>,
    pub created_at: OffsetDateTime,
    pub deleted_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailboxAddress {
    pub address: String,
    pub mailbox_id: Uuid,
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub is_primary: bool,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailboxMember {
    pub mailbox_id: Uuid,
    pub user_id: Uuid,
    pub permission: MailboxPermission,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailboxMembership {
    pub mailbox: Mailbox,
    pub permission: MailboxPermission,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailboxSignature {
    pub mailbox_id: Uuid,
    pub html: String,
    pub on_new_mail: bool,
    pub on_replies: bool,
    pub changed_at: OffsetDateTime,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct MailboxQuery {
    pub tenant_id: Option<Uuid>,
    pub domain_id: Option<Uuid>,
    pub status: Option<MailboxStatus>,
    pub limit: usize,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ExternalLogin {
    pub provider: String,
    pub subject: String,
    pub user_id: Uuid,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AdminApiKey {
    pub id: Uuid,
    pub name: String,
    pub prefix: String,
    pub key_hash: Vec<u8>,
    pub scopes: String,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
    pub revoked_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UserAccessToken {
    pub token_hash: Vec<u8>,
    pub user_id: Uuid,
    pub agent_connection_id: Option<Uuid>,
    pub audience: Option<String>,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppPassword {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub password_hash: Vec<u8>,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AgentConnection {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub mailbox_ids: Vec<Uuid>,
    pub can_draft: bool,
    pub can_organize: bool,
    pub send_mode: AgentSendMode,
    pub recipient_rule: AgentRecipientRule,
    pub recipients: Vec<String>,
    pub daily_send_limit: i64,
    pub client_id: Option<String>,
    pub key_hash: Option<Vec<u8>>,
    pub refresh_token_hash: Option<Vec<u8>>,
    pub previous_refresh_token_hash: Option<Vec<u8>>,
    pub refresh_token_rotated_at: Option<OffsetDateTime>,
    pub refresh_secret: Option<Vec<u8>>,
    pub send_day: i64,
    pub send_count: i64,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
    pub revoked_at: Option<OffsetDateTime>,
}

impl AgentConnection {
    pub fn sent_on(&self, day: OffsetDateTime) -> i64 {
        if self.send_day == instants::day_number(day) { self.send_count } else { 0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EndedAgentConnections {
    pub revoked_before: OffsetDateTime,
    pub unfinished_before: OffsetDateTime,
    pub unused_before: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OAuthClient {
    pub client_id: String,
    pub name: String,
    pub redirect_uris: Vec<String>,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct OAuthCode {
    pub code_hash: Vec<u8>,
    pub agent_connection_id: Uuid,
    pub client_id: String,
    pub redirect_uri: String,
    pub code_challenge: String,
    pub resource: String,
    pub expires_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailImport {
    pub id: Uuid,
    pub mailbox_id: Uuid,
    pub user_id: Uuid,
    pub source: MailImportSource,
    pub state: MailImportState,
    pub source_name: String,
    pub connection_protected: Option<Vec<u8>>,
    pub progress_json: String,
    pub total_messages: i64,
    pub copied_messages: i64,
    pub skipped_messages: i64,
    pub last_error: Option<String>,
    pub created_at: OffsetDateTime,
    pub finished_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailImportProgress {
    pub progress_json: String,
    pub total_messages: i64,
    pub copied_messages: i64,
    pub skipped_messages: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatewayLink {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_id: Uuid,
    pub domain_id: Uuid,
    pub is_shared: bool,
    pub name: String,
    pub secret_hash: Vec<u8>,
    pub send_day: i64,
    pub send_count: i64,
    pub created_at: OffsetDateTime,
    pub last_connected_at: OffsetDateTime,
}

impl GatewayLink {
    pub fn sent_on(&self, day: OffsetDateTime) -> i64 {
        if self.send_day == instants::day_number(day) { self.send_count } else { 0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatewayAddress {
    pub address: String,
    pub link_id: Uuid,
    pub domain_id: Uuid,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FormerGatewayAddress {
    pub address: String,
    pub user_id: Uuid,
    pub domain_id: Uuid,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatewayLinkRequest {
    pub secret_hash: Vec<u8>,
    pub code: String,
    pub name: String,
    pub asked_from: String,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatewayCorrespondent {
    pub link_id: Uuid,
    pub address: String,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GatewayLinkApproval {
    Linked,
    RequestGone,
    TooManyLinks,
    TooManyFormerAddresses,
    AddressTaken,
}

#[derive(Debug, Clone, PartialEq)]
pub struct GatewayConnection {
    pub id: Uuid,
    pub url: String,
    pub name: String,
    pub secret_protected: Vec<u8>,
    pub domain_id: Uuid,
    pub is_shared: bool,
    pub address: String,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageSnapshot {
    pub day: i64,
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub mailbox_id: Uuid,
    pub mailbox_bytes: i64,
    pub inbound_bytes: i64,
    pub history_bytes: i64,
    pub message_count: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HistoryDay {
    pub day: i64,
    pub tenant_id: Uuid,
    pub domain_id: Option<Uuid>,
    pub bytes: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DomainBytes {
    pub tenant_id: Uuid,
    pub domain_id: Option<Uuid>,
    pub bytes: i64,
}

stored_enum!(UsageLevel {
    Tenant = 0 => "tenant",
    Domain = 1 => "domain",
    Mailbox = 2 => "mailbox",
});

#[derive(Debug, Clone, PartialEq)]
pub struct UsageQuery {
    pub level: UsageLevel,
    pub tenant_id: Option<Uuid>,
    pub first_day: i64,
    pub last_day: i64,
    pub limit: usize,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyUsage {
    pub day: i64,
    pub tenant_id: Uuid,
    pub domain_id: Option<Uuid>,
    pub mailbox_id: Option<Uuid>,
    pub mailbox_bytes: i64,
    pub inbound_bytes: i64,
    pub history_bytes: i64,
    pub message_count: i64,
    pub mailbox_count: i64,
}
