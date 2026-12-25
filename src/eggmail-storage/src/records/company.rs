use time::OffsetDateTime;
use uuid::Uuid;

use super::stored_enum;

stored_enum!(SecondFactorKind {
    AuthenticatorApp = 0 => "authenticator_app",
    Passkey = 1 => "passkey",
});

stored_enum!(ActorKind {
    Person = 0 => "person",
    ApiKey = 1 => "api_key",
    AdminKey = 2 => "admin_key",
    Assistant = 3 => "assistant",
    Server = 4 => "server",
});

stored_enum!(RuleDirection {
    Incoming = 0 => "incoming",
    Outgoing = 1 => "outgoing",
});

stored_enum!(GroupWriters {
    Members = 0 => "members",
    Company = 1 => "company",
    Everyone = 2 => "everyone",
});

stored_enum!(CollectionKind {
    Contacts = 0 => "contacts",
    Calendar = 1 => "calendar",
});

#[derive(Debug, Clone, PartialEq)]
pub struct SecondFactor {
    pub id: Uuid,
    pub user_id: Uuid,
    pub kind: SecondFactorKind,
    pub name: String,
    pub secret_protected: Option<Vec<u8>>,
    pub credential: Option<Vec<u8>>,
    pub public_key: Option<Vec<u8>>,
    pub sign_count: i64,
    pub last_step: i64,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveryCode {
    pub code_hash: Vec<u8>,
    pub user_id: Uuid,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PendingSignIn {
    pub token_hash: Vec<u8>,
    pub user_id: Option<Uuid>,
    pub challenge: Vec<u8>,
    pub is_remembered: bool,
    pub expires_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct IdentityProvider {
    pub tenant_id: Uuid,
    pub name: String,
    pub issuer: String,
    pub client_id: String,
    pub client_secret_protected: Option<Vec<u8>>,
    pub links_by_address: bool,
    pub enabled: bool,
    pub created_at: OffsetDateTime,
    pub changed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AuditEntry {
    pub id: Uuid,
    pub at: OffsetDateTime,
    pub tenant_id: Option<Uuid>,
    pub actor_kind: ActorKind,
    pub actor_id: Option<Uuid>,
    pub actor_name: String,
    pub address: Option<String>,
    pub action: String,
    pub object_kind: String,
    pub object_key: Option<String>,
    pub object_name: Option<String>,
    pub detail_json: String,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AuditQuery {
    pub tenant_id: Option<Uuid>,
    pub action: Option<String>,
    pub actor: Option<String>,
    pub object: Option<String>,
    pub from: Option<OffsetDateTime>,
    pub to: Option<OffsetDateTime>,
    pub limit: usize,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SenderRule {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub mailbox_id: Option<Uuid>,
    pub pattern: String,
    pub is_trusted: bool,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CompanyRule {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub order: i64,
    pub name: String,
    pub enabled: bool,
    pub direction: RuleDirection,
    pub rule_json: String,
    pub changed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailGroup {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub address: String,
    pub name: String,
    pub who_may_write: GroupWriters,
    pub is_moderated: bool,
    pub external_id: Option<String>,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailGroupMember {
    pub group_id: Uuid,
    pub address: String,
    pub is_moderator: bool,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct LegalHold {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub mailbox_ids: Vec<Uuid>,
    pub created_by: String,
    pub created_at: OffsetDateTime,
    pub released_at: Option<OffsetDateTime>,
}

impl LegalHold {
    pub fn covers(&self, tenant_id: Uuid, mailbox_id: Uuid) -> bool {
        self.released_at.is_none()
            && self.tenant_id == tenant_id
            && (self.mailbox_ids.is_empty() || self.mailbox_ids.contains(&mailbox_id))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct DmarcReport {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub domain_id: Uuid,
    pub reporter: String,
    pub report_name: String,
    pub begins_at: OffsetDateTime,
    pub ends_at: OffsetDateTime,
    pub policy_json: String,
    pub received_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DmarcReportRow {
    pub dmarc_report_id: Uuid,
    pub position: i64,
    pub source: String,
    pub message_count: i64,
    pub disposition: String,
    pub dkim: String,
    pub spf: String,
    pub header_from: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DmarcSource {
    pub source: String,
    pub message_count: i64,
    pub passed: i64,
    pub refused: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DmarcObservation {
    pub day: i64,
    pub policy_domain: String,
    pub source: String,
    pub header_from: String,
    pub envelope_from: String,
    pub disposition: String,
    pub dkim: String,
    pub spf: String,
    pub policy_json: String,
    pub message_count: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct PushSubscription {
    pub id: Uuid,
    pub user_id: Uuid,
    pub endpoint: String,
    pub client_key: Vec<u8>,
    pub auth_secret: Vec<u8>,
    pub program: String,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct UserPreference {
    pub user_id: Uuid,
    pub value_json: String,
    pub changed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SendingAddress {
    pub id: Uuid,
    pub name: String,
    pub address: String,
    pub host_name: String,
    pub enabled: bool,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Collection {
    pub id: Uuid,
    pub user_id: Uuid,
    pub kind: CollectionKind,
    pub name: String,
    pub color: Option<String>,
    pub change_sequence: i64,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CollectionShare {
    pub collection_id: Uuid,
    pub user_id: Uuid,
    pub can_write: bool,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CollectionAccess {
    Own,
    Write,
    Read,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VisibleCollection {
    pub collection: Collection,
    pub access: CollectionAccess,
}

impl CollectionAccess {
    pub fn name(self) -> &'static str {
        match self {
            Self::Own => "own",
            Self::Write => "write",
            Self::Read => "read",
        }
    }

    pub fn is_own(self) -> bool {
        self == Self::Own
    }

    pub fn may_write(self) -> bool {
        self != Self::Read
    }
}

impl CollectionShare {
    pub fn access(&self) -> CollectionAccess {
        if self.can_write { CollectionAccess::Write } else { CollectionAccess::Read }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct CollectionItem {
    pub collection_id: Uuid,
    pub id: Uuid,
    pub name: String,
    pub uid: String,
    pub content: String,
    pub starts_at: Option<OffsetDateTime>,
    pub ends_at: Option<OffsetDateTime>,
    pub is_recurring: bool,
    pub search_text: String,
    pub change_sequence: i64,
    pub deleted_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ItemCondition {
    #[default]
    Always,
    IfNew,
    IfUnchanged(i64),
}

#[derive(Debug, Clone, PartialEq)]
pub enum ItemStoreResult {
    Stored(CollectionItem),
    ConditionFailed,
    UidTaken(String),
    CollectionNotFound,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CollectionChanges {
    pub latest: i64,
    pub changed: Vec<CollectionItem>,
    pub removed: Vec<String>,
}
