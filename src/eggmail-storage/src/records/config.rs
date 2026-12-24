use time::OffsetDateTime;
use uuid::Uuid;

use super::stored_enum;

stored_enum!(SuppressionReason {
    HardBounce = 0 => "hard_bounce",
    Complaint = 1 => "complaint",
    Manual = 2 => "manual",
    Unsubscribe = 3 => "unsubscribe",
});

stored_enum!(DomainStatus {
    Pending = 0 => "pending",
    Verifying = 1 => "verifying",
    Verified = 2 => "verified",
    TemporaryFailure = 3 => "temporary_failure",
    Failed = 4 => "failed",
});

stored_enum!(DashboardRole {
    Tenant = 0 => "tenant",
    Admin = 1 => "admin",
    Member = 2 => "member",
});

stored_enum!(TlsPolicyLevel {
    None = 0 => "none",
    May = 1 => "may",
    Encrypt = 2 => "encrypt",
    Verify = 3 => "verify",
});

#[derive(Debug, Clone, PartialEq)]
pub struct Tenant {
    pub id: Uuid,
    pub name: String,
    pub slug: String,
    pub enabled: bool,
    pub created_at: OffsetDateTime,
    pub store_attachments: bool,
    pub external_id: Option<String>,
    pub quota_bytes: Option<i64>,
    pub policy_json: Option<String>,
    pub sending_address_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ApiKey {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub prefix: String,
    pub key_hash: Vec<u8>,
    pub scopes: String,
    pub created_at: OffsetDateTime,
    pub last_used_at: Option<OffsetDateTime>,
    pub revoked_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SmtpCredential {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub user_name: String,
    pub password_hash: String,
    pub enabled: bool,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Domain {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub name: String,
    pub status: DomainStatus,
    pub return_path_host: Option<String>,
    pub return_path_verified: bool,
    pub created_at: OffsetDateTime,
    pub last_checked_at: Option<OffsetDateTime>,
    pub next_check_at: Option<OffsetDateTime>,
    pub consecutive_failures: i64,
    pub temporary_failure_since: Option<OffsetDateTime>,
    pub sending_paused: bool,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DkimKey {
    pub id: Uuid,
    pub domain_id: Uuid,
    pub selector: String,
    pub private_key_protected: Vec<u8>,
    pub public_key_base64: String,
    pub created_at: OffsetDateTime,
    pub active: bool,
    pub retired_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct VerpKey {
    pub key_id: u8,
    pub key_protected: Vec<u8>,
    pub created_at: OffsetDateTime,
    pub activates_at: OffsetDateTime,
    pub retired_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct EncryptionKey {
    pub key_id: i64,
    pub wrapped_key: Vec<u8>,
    pub wrapped_by: String,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ObjectEncryptionKey {
    pub key_id: i64,
    pub key_protected: Vec<u8>,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Suppression {
    pub tenant_id: Uuid,
    pub address: String,
    pub reason: SuppressionReason,
    pub source: Option<String>,
    pub created_at: OffsetDateTime,
    pub message_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WebhookEndpoint {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub url: String,
    pub secret_protected: Vec<u8>,
    pub event_types: Vec<String>,
    pub enabled: bool,
    pub disabled_reason: Option<String>,
    pub disabled_at: Option<OffsetDateTime>,
    pub created_at: OffsetDateTime,
    pub failing_since: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DashboardUser {
    pub id: Uuid,
    pub user_name: String,
    pub password_hash: String,
    pub role: DashboardRole,
    pub tenant_id: Option<Uuid>,
    pub enabled: bool,
    pub created_at: OffsetDateTime,
    pub external_id: Option<String>,
    pub display_name: Option<String>,
    pub scopes: Option<String>,
    pub has_second_factor: bool,
}

impl DashboardUser {
    pub fn is_active_admin(&self) -> bool {
        self.enabled && self.role == DashboardRole::Admin
    }

    pub fn is_active_company_admin(&self) -> bool {
        self.enabled && self.role == DashboardRole::Tenant && self.scopes.is_none()
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct DashboardUserChange {
    pub password_hash: Option<String>,
    pub role: Option<DashboardRole>,
    pub tenant_id: Option<Uuid>,
    pub enabled: Option<bool>,
    pub external_id: Option<Option<String>>,
    pub display_name: Option<Option<String>>,
    pub scopes: Option<Option<String>>,
    pub user_name: Option<String>,
    pub only_if_password_hash: Option<String>,
    pub keeps_company_admin: bool,
}

impl DashboardUserChange {
    pub fn apply(&self, user: &DashboardUser) -> Option<DashboardUser> {
        let role = self.role.unwrap_or(user.role);
        let tenant_id = self.tenant_id.or(user.tenant_id).filter(|_| role != DashboardRole::Admin);
        let has_missing_tenant = self.role.is_some() && role != DashboardRole::Admin && tenant_id.is_none();
        let is_other_password = self.only_if_password_hash.as_ref().is_some_and(|hash| *hash != user.password_hash);
        (!has_missing_tenant && !is_other_password).then(|| DashboardUser {
            id: user.id,
            user_name: self.user_name.clone().unwrap_or_else(|| user.user_name.clone()),
            password_hash: self.password_hash.clone().unwrap_or_else(|| user.password_hash.clone()),
            role,
            tenant_id,
            enabled: self.enabled.unwrap_or(user.enabled),
            created_at: user.created_at,
            external_id: self
                .external_id
                .clone()
                .unwrap_or_else(|| user.external_id.clone())
                .filter(|_| tenant_id.is_some()),
            display_name: self.display_name.clone().unwrap_or_else(|| user.display_name.clone()),
            scopes: self
                .scopes
                .clone()
                .unwrap_or_else(|| user.scopes.clone())
                .filter(|_| role == DashboardRole::Tenant),
            has_second_factor: user.has_second_factor,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum EndedSessions {
    #[default]
    None,
    All,
    AllExcept(Vec<u8>),
}

#[derive(Debug, Clone, PartialEq)]
pub enum DashboardUserUpdate {
    Applied(DashboardUser),
    NotFound,
    WouldRemoveLastAdmin,
    ChangedMeanwhile,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DomainRemoval {
    Removed,
    HasMailboxes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DashboardUserRemoval {
    Removed,
    NotFound,
    WouldRemoveLastAdmin,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DashboardSession {
    pub id_hash: Vec<u8>,
    pub user_id: Uuid,
    pub csrf_token: String,
    pub created_at: OffsetDateTime,
    pub last_seen_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
    pub is_remembered: bool,
    pub address: Option<String>,
    pub program: Option<String>,
    pub signed_in_by: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Setting {
    pub key: String,
    pub tenant_id: Option<Uuid>,
    pub value_json: String,
    pub updated_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TlsPolicy {
    pub id: Uuid,
    pub domain_pattern: String,
    pub level: TlsPolicyLevel,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RelayRoute {
    pub id: Uuid,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tls_mode: String,
    pub user_name: Option<String>,
    pub password_protected: Option<Vec<u8>>,
    pub priority: i64,
    pub enabled: bool,
    pub domains: Vec<String>,
    pub sending_domains: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct StoredCertificate {
    pub id: Uuid,
    pub name: String,
    pub subjects: Vec<String>,
    pub not_before: OffsetDateTime,
    pub not_after: OffsetDateTime,
    pub chain_pem: String,
    pub private_key_protected: Vec<u8>,
    pub source: String,
    pub thumbprint: String,
    pub active: bool,
    pub version: i64,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcmeAccount {
    pub id: Uuid,
    pub directory_url: String,
    pub email: String,
    pub account_key_protected: Vec<u8>,
    pub account_url: Option<String>,
    pub created_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AcmeRenewal {
    pub certificate_name: String,
    pub status: String,
    pub last_attempt_at: Option<OffsetDateTime>,
    pub next_attempt_at: Option<OffsetDateTime>,
    pub failures: i64,
    pub last_error: Option<String>,
    pub challenge_state_json: Option<String>,
    pub advice_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Lease {
    pub name: String,
    pub owner: String,
    pub lease_until: OffsetDateTime,
    pub fencing_token: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct DomainRecordCheck {
    pub domain_id: Uuid,
    pub record_key: String,
    pub status: String,
    pub found: Option<String>,
    pub checked_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TlsReportBucket {
    pub id: Uuid,
    pub day: i64,
    pub policy_domain: String,
    pub data_json: String,
    pub attempts: i64,
    pub created_at: OffsetDateTime,
}

stored_enum!(CounterScope {
    Global = 0 => "global",
    Tenant = 1 => "tenant",
    SendingDomain = 2 => "sending_domain",
});

stored_enum!(CounterWindow {
    Hour = 0 => "hour",
    Day = 1 => "day",
});

#[derive(Debug, Clone, PartialEq)]
pub struct SendingCounter {
    pub scope: CounterScope,
    pub tenant_id: Uuid,
    pub domain: String,
    pub window: CounterWindow,
    pub window_index: i64,
    pub count: i64,
}

stored_enum!(SwitchRole {
    Source = 0 => "Source",
    Target = 1 => "Target",
});

stored_enum!(SwitchStage {
    Active = 0 => "Active",
    Quiescing = 1 => "Quiescing",
    Draining = 2 => "Draining",
    Fenced = 3 => "Fenced",
    Finalized = 4 => "Finalized",
    Importing = 5 => "Importing",
    Verified = 6 => "Verified",
    Confirmed = 7 => "Confirmed",
});

#[derive(Debug, Clone, PartialEq)]
pub struct SwitchState {
    pub switch_id: Uuid,
    pub role: SwitchRole,
    pub stage: SwitchStage,
    pub updated_at: OffsetDateTime,
    pub detail: Option<String>,
}
