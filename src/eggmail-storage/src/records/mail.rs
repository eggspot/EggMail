use std::ops::{BitOr, BitOrAssign, RangeInclusive};

use bytes::Bytes;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{StoredBody, stored_enum};

stored_enum!(MailFolderRole {
    None = 0 => "none",
    Inbox = 1 => "inbox",
    Sent = 2 => "sent",
    Drafts = 3 => "drafts",
    Archive = 4 => "archive",
    Spam = 5 => "spam",
    Trash = 6 => "trash",
    Snoozed = 7 => "snoozed",
    Scheduled = 8 => "scheduled",
});

stored_enum!(MailTimerKind {
    Snooze = 0 => "snooze",
    Send = 1 => "send",
});

impl MailFolderRole {
    pub const STANDARD: [Self; 6] = [Self::Inbox, Self::Drafts, Self::Sent, Self::Archive, Self::Spam, Self::Trash];

    pub fn standard_name(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Inbox => "INBOX",
            Self::Sent => "Sent",
            Self::Drafts => "Drafts",
            Self::Archive => "Archive",
            Self::Spam => "Spam",
            Self::Trash => "Trash",
            Self::Snoozed => "Snoozed",
            Self::Scheduled => "Scheduled",
        }
    }

    pub fn discards_mail(self) -> bool {
        matches!(self, Self::Spam | Self::Trash)
    }
}

stored_enum!(MailMessageKind {
    Received = 0 => "received",
    Sent = 1 => "sent",
    Draft = 2 => "draft",
    Imported = 3 => "imported",
    Notice = 4 => "notice",
});

stored_enum!(MailApprovalState {
    Waiting = 0 => "waiting",
    Approved = 1 => "approved",
    Rejected = 2 => "rejected",
});

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct MailFlags(u8);

impl MailFlags {
    pub const NONE: Self = Self(0);
    pub const SEEN: Self = Self(1);
    pub const FLAGGED: Self = Self(2);
    pub const ANSWERED: Self = Self(4);
    pub const FORWARDED: Self = Self(8);
    pub const DRAFT: Self = Self(16);
    pub const DELETED: Self = Self(32);
    pub(crate) const ALL: [Self; 6] =
        [Self::SEEN, Self::FLAGGED, Self::ANSWERED, Self::FORWARDED, Self::DRAFT, Self::DELETED];

    pub fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }

    #[must_use]
    pub fn without(self, flags: Self) -> Self {
        Self(self.0 & !flags.0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl BitOr for MailFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for MailFlags {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailFolder {
    pub id: Uuid,
    pub role: MailFolderRole,
    pub name: String,
    pub uid_validity: i64,
    pub uid_next: i64,
    pub message_count: i64,
    pub unseen_count: i64,
    pub is_subscribed: bool,
    pub change_sequence: i64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailMessage {
    pub mailbox_id: Uuid,
    pub id: Uuid,
    pub thread_id: Uuid,
    pub folder_id: Uuid,
    pub uid: i64,
    pub change_sequence: i64,
    pub added_sequence: i64,
    pub kind: MailMessageKind,
    pub received_at: OffsetDateTime,
    pub sent_at: Option<OffsetDateTime>,
    pub message_id_header: Option<String>,
    pub in_reply_to: Option<String>,
    pub reference_ids: Option<String>,
    pub subject: Option<String>,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
    pub addresses_json: String,
    pub snippet: String,
    pub size: i64,
    pub flags: MailFlags,
    pub keywords: String,
    pub attachment_count: i64,
    pub structure_json: String,
    pub verdict_json: Option<String>,
    pub outbound_message_id: Option<Uuid>,
    pub delivery_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailBody {
    pub id: Uuid,
    pub content: StoredBody,
    pub size: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailDestination {
    Folder(Uuid),
    Role(MailFolderRole),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum MailDuplicateRule {
    #[default]
    KeepBoth,
    SameIdInFolder,
    SameMessageInMailbox,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailContact {
    pub address: String,
    pub name: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct NewMailMessage {
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub mailbox_id: Uuid,
    pub destination: MailDestination,
    pub kind: MailMessageKind,
    pub received_at: OffsetDateTime,
    pub sent_at: Option<OffsetDateTime>,
    pub message_id_header: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub subject: Option<String>,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
    pub addresses_json: String,
    pub snippet: String,
    pub flags: MailFlags,
    pub keywords: Vec<String>,
    pub attachment_count: i64,
    pub structure_json: String,
    pub verdict_json: Option<String>,
    pub outbound_message_id: Option<Uuid>,
    pub delivery_json: Option<String>,
    pub raw: Bytes,
    pub object_key: Option<String>,
    pub size: i64,
    pub digest: Vec<u8>,
    pub search_terms: Vec<String>,
    pub quota_bytes: Option<i64>,
    pub duplicate_rule: MailDuplicateRule,
    pub written_to: Vec<MailContact>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MailStoreResult {
    Stored(Box<MailMessage>),
    Duplicate(Box<MailMessage>),
    OverQuota,
    FolderNotFound,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailThread {
    pub id: Uuid,
    pub folder_id: Uuid,
    pub latest_at: OffsetDateTime,
    pub message_count: i64,
    pub unseen_count: i64,
    pub latest: MailMessage,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailThreadEntry {
    pub thread_id: Uuid,
    pub kind: MailMessageKind,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
    pub is_flagged: bool,
    pub is_draft: bool,
    pub has_attachment: bool,
    pub keywords: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailQuery {
    pub text: Option<String>,
    pub folder_id: Option<Uuid>,
    pub from: Option<String>,
    pub keyword: Option<String>,
    pub is_seen: Option<bool>,
    pub is_flagged: Option<bool>,
    pub has_attachment: Option<bool>,
    pub after: Option<OffsetDateTime>,
    pub before: Option<OffsetDateTime>,
    pub includes_discarded: bool,
    pub limit: usize,
    pub cursor: Option<String>,
}

impl Default for MailQuery {
    fn default() -> Self {
        Self {
            text: None,
            folder_id: None,
            from: None,
            keyword: None,
            is_seen: None,
            is_flagged: None,
            has_attachment: None,
            after: None,
            before: None,
            includes_discarded: false,
            limit: 50,
            cursor: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MailUpdate {
    pub set: MailFlags,
    pub clear: MailFlags,
    pub add_keywords: Vec<String>,
    pub remove_keywords: Vec<String>,
    pub move_to_folder_id: Option<Uuid>,
    pub received_at: Option<OffsetDateTime>,
    pub unchanged_since: Option<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailChangedMessage {
    pub previous_folder_id: Uuid,
    pub previous_uid: i64,
    pub message: MailMessage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MailUpdateRefusal {
    FolderNotFound,
    OverQuota,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MailUpdateResult {
    pub changed: Vec<MailChangedMessage>,
    pub skipped_as_modified: Vec<Uuid>,
    pub refusal: Option<MailUpdateRefusal>,
}

impl MailUpdateResult {
    pub(crate) fn refused(refusal: MailUpdateRefusal) -> Self {
        Self { refusal: Some(refusal), ..Self::default() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailRemoval {
    pub folder_id: Uuid,
    pub uid: i64,
    pub message_id: Uuid,
    pub change_sequence: i64,
    pub was_moved: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MailChanges {
    pub next_since: i64,
    pub has_more: bool,
    pub needs_resync: bool,
    pub folders: Vec<MailFolder>,
    pub messages: Vec<MailMessage>,
    pub removals: Vec<MailRemoval>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailboxUsage {
    pub mailbox_id: Uuid,
    pub used_bytes: i64,
    pub message_count: i64,
    pub change_sequence: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TenantMailUsage {
    pub tenant_id: Uuid,
    pub used_bytes: i64,
    pub message_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailFolderResult {
    Done(MailFolder),
    NotFound,
    NameTaken,
    Protected,
    TooMany,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MailFolderEmptied {
    pub deleted: usize,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailUids {
    Range(RangeInclusive<i64>),
    Listed(Vec<i64>),
}

impl MailUids {
    pub const ALL: Self = Self::Range(1..=i64::MAX);
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailHeaderBlock {
    pub uid: i64,
    pub message_id: Uuid,
    pub header: Option<Bytes>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailUidEntry {
    pub uid: i64,
    pub message_id: Uuid,
    pub change_sequence: i64,
    pub flags: MailFlags,
    pub keywords: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailUpload {
    pub mailbox_id: Uuid,
    pub id: Uuid,
    pub file_name: String,
    pub content_type: String,
    pub content: Vec<u8>,
    pub created_at: OffsetDateTime,
    pub expires_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailApproval {
    pub mailbox_id: Uuid,
    pub id: Uuid,
    pub draft_id: Uuid,
    pub agent_connection_id: Uuid,
    pub fingerprint: String,
    pub state: MailApprovalState,
    pub requested_at: OffsetDateTime,
    pub decided_by_user_id: Option<Uuid>,
    pub decided_at: Option<OffsetDateTime>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentActivity {
    pub agent_connection_id: Uuid,
    pub id: Uuid,
    pub mailbox_id: Option<Uuid>,
    pub at: OffsetDateTime,
    pub action: String,
    pub detail: Option<String>,
    pub refused: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailRule {
    pub mailbox_id: Uuid,
    pub id: Uuid,
    pub order: i64,
    pub name: String,
    pub enabled: bool,
    pub rule_json: String,
    pub changed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailboxPreference {
    pub mailbox_id: Uuid,
    pub auto_reply_json: Option<String>,
    pub forward_json: Option<String>,
    pub changed_at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MailLabel {
    pub mailbox_id: Uuid,
    pub id: Uuid,
    pub name: String,
    pub color: String,
    pub keyword: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailTemplate {
    pub mailbox_id: Uuid,
    pub id: Uuid,
    pub name: String,
    pub subject: String,
    pub html: String,
    pub changed_at: OffsetDateTime,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MailTimer {
    pub mailbox_id: Uuid,
    pub message_id: Uuid,
    pub kind: MailTimerKind,
    pub due_at: OffsetDateTime,
    pub user_id: Uuid,
    pub return_folder_id: Option<Uuid>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HeldMessage {
    pub mailbox_id: Uuid,
    pub id: Uuid,
    pub tenant_id: Uuid,
    pub body_id: Uuid,
    pub received_at: OffsetDateTime,
    pub removed_at: OffsetDateTime,
    pub subject: Option<String>,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
    pub addresses_json: String,
    pub snippet: String,
    pub size: i64,
    pub attachment_count: i64,
    pub structure_json: String,
    pub terms: String,
}
