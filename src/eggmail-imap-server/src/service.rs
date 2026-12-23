use std::error::Error;
use std::fmt;
use std::future::Future;
use std::net::IpAddr;
use std::ops::RangeInclusive;

use bytes::Bytes;
use eggmail_mime::MessageStructure;
use eggmail_mime::structure::MessageEnvelope;
use eggmail_smtp_protocol::PlainCredentials;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::flags::{FlagSet, SystemFlags};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInRefusal {
    WrongCredentials,
    TooManyAttempts,
    Unavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    ReadWrite,
    ReadOnly,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpecialUse {
    Drafts,
    Sent,
    Archive,
    Junk,
    Trash,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    pub id: Uuid,
    pub name: String,
    pub special_use: Option<SpecialUse>,
    pub uid_validity: u32,
    pub uid_next: u32,
    pub message_count: u32,
    pub unseen_count: u32,
    pub is_subscribed: bool,
    pub mod_sequence: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quota {
    pub used_bytes: u64,
    pub limit_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UidSelection {
    Range(RangeInclusive<u32>),
    Listed(Vec<u32>),
}

impl UidSelection {
    pub const ALL: Self = Self::Range(1..=u32::MAX);
    pub const MAX_LISTED: usize = 1000;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageState {
    pub uid: u32,
    pub id: Uuid,
    pub mod_sequence: u64,
    pub flags: FlagSet,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageDetails {
    pub state: MessageState,
    pub received_at: OffsetDateTime,
    pub sent_at: Option<OffsetDateTime>,
    pub size: u64,
    pub envelope: MessageEnvelope,
    pub structure: MessageStructure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageHeader {
    pub uid: u32,
    pub id: Uuid,
    pub header: Option<Bytes>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FlagChange {
    pub set: SystemFlags,
    pub clear: SystemFlags,
    pub add_keywords: Vec<String>,
    pub remove_keywords: Vec<String>,
    pub unchanged_since: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FlagsChanged {
    pub changed: Vec<MessageState>,
    pub modified_meanwhile: Vec<Uuid>,
}

impl FlagsChanged {
    pub(crate) fn concerns(&self, message: Uuid) -> bool {
        self.modified_meanwhile.contains(&message) || self.changed.iter().any(|state| state.id == message)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CopiedMessage {
    pub from_uid: u32,
    pub to_uid: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewMessage {
    pub content: Bytes,
    pub flags: FlagSet,
    pub received_at: Option<OffsetDateTime>,
}

#[derive(Debug)]
pub enum MailboxError {
    FolderNotFound,
    FolderExists,
    OverQuota,
    NotPossible(&'static str),
    LimitReached(&'static str),
    Unavailable(Box<dyn Error + Send + Sync>),
}

impl fmt::Display for MailboxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::FolderNotFound => "There is no folder with this name",
            Self::FolderExists => "A folder with this name exists already",
            Self::OverQuota => "The mailbox is full",
            Self::NotPossible(reason) | Self::LimitReached(reason) => reason,
            Self::Unavailable(_) => "The mailbox cannot be reached right now",
        })
    }
}

impl Error for MailboxError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Unavailable(source) => Some(source.as_ref()),
            _ => None,
        }
    }
}

pub trait ImapService: Send + Sync + 'static {
    type Mailbox: ImapMailbox;

    fn sign_in(
        &self,
        client: IpAddr,
        credentials: PlainCredentials,
    ) -> impl Future<Output = Result<Self::Mailbox, SignInRefusal>> + Send;
}

pub trait FolderWatch: Send {
    fn changed(&mut self) -> impl Future<Output = bool> + Send;
}

pub trait ImapMailbox: Send + Sync + 'static {
    type Watch: FolderWatch;

    fn access(&self) -> impl Future<Output = Result<Access, MailboxError>> + Send;

    fn watch(&self) -> impl Future<Output = Result<Self::Watch, MailboxError>> + Send;

    fn quota(&self) -> impl Future<Output = Result<Quota, MailboxError>> + Send;

    fn folders(&self) -> impl Future<Output = Result<Vec<Folder>, MailboxError>> + Send;

    fn create_folder(&self, name: &str) -> impl Future<Output = Result<(), MailboxError>> + Send;

    fn rename_folder(&self, folder: Uuid, name: &str) -> impl Future<Output = Result<(), MailboxError>> + Send;

    fn set_subscribed(
        &self,
        folder: Uuid,
        is_subscribed: bool,
    ) -> impl Future<Output = Result<(), MailboxError>> + Send;

    fn delete_folder(&self, folder: Uuid) -> impl Future<Output = Result<(), MailboxError>> + Send;

    fn states(
        &self,
        folder: Uuid,
        uids: &UidSelection,
        changed_since: u64,
    ) -> impl Future<Output = Result<Vec<MessageState>, MailboxError>> + Send;

    fn removed_uids(
        &self,
        folder: Uuid,
        since: u64,
    ) -> impl Future<Output = Result<Option<Vec<u32>>, MailboxError>> + Send;

    fn details(
        &self,
        folder: Uuid,
        uids: &UidSelection,
    ) -> impl Future<Output = Result<Vec<MessageDetails>, MailboxError>> + Send;

    fn headers(
        &self,
        folder: Uuid,
        uids: &UidSelection,
    ) -> impl Future<Output = Result<Vec<MessageHeader>, MailboxError>> + Send;

    fn content(&self, message: Uuid) -> impl Future<Output = Result<Option<Bytes>, MailboxError>> + Send;

    fn uids_with_words(
        &self,
        folder: Uuid,
        words: &str,
    ) -> impl Future<Output = Result<Vec<u32>, MailboxError>> + Send;

    fn change_flags(
        &self,
        messages: &[Uuid],
        change: &FlagChange,
    ) -> impl Future<Output = Result<FlagsChanged, MailboxError>> + Send;

    fn copy(
        &self,
        messages: &[Uuid],
        to_folder: Uuid,
    ) -> impl Future<Output = Result<Vec<CopiedMessage>, MailboxError>> + Send;

    fn move_to(
        &self,
        messages: &[Uuid],
        to_folder: Uuid,
    ) -> impl Future<Output = Result<Vec<CopiedMessage>, MailboxError>> + Send;

    fn delete(&self, messages: &[Uuid]) -> impl Future<Output = Result<(), MailboxError>> + Send;

    fn append(
        &self,
        folder: Uuid,
        message: NewMessage,
    ) -> impl Future<Output = Result<u32, MailboxError>> + Send;
}
