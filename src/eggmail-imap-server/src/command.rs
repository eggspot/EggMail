use bytes::Bytes;
use time::{Date, OffsetDateTime};

use crate::flags::{FlagSet, SystemFlags};
pub use crate::number_sets::NumberSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub tag: String,
    pub command: Command,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Capability,
    Noop,
    Check,
    Logout,
    StartTls,
    Identify,
    Authenticate { mechanism: String, initial_response: Option<String> },
    Login { user_name: String, password: String },
    Enable(Vec<String>),
    Select(Selecting),
    Create(String),
    Delete(String),
    Rename { from: String, to: String },
    SetSubscribed { folder: String, is_subscribed: bool },
    List(Listing),
    Namespace,
    Status { folder: String, items: Vec<StatusItem> },
    Append(Box<Appending>),
    Idle,
    GetQuota { root: String },
    GetQuotaRoot { folder: String },
    Close,
    Unselect,
    Expunge { uids: Option<NumberSet> },
    Search { numbering: Numbering, criterion: Criterion },
    SearchInUnknownCharset,
    Fetch(Fetching),
    Store(Storing),
    Copy(Copying),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Numbering {
    Sequence,
    Uid,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selecting {
    pub folder: String,
    pub is_read_only: bool,
    pub wants_mod_sequences: bool,
    pub known_state: Option<KnownState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownState {
    pub uid_validity: u32,
    pub mod_sequence: u64,
    pub uids: Option<NumberSet>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Listing {
    pub reference: String,
    pub patterns: Vec<String>,
    pub is_lsub: bool,
    pub only_subscribed: bool,
    pub only_special_use: bool,
    pub matches_below: bool,
    pub shows_subscribed: bool,
    pub status: Vec<StatusItem>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusItem {
    Messages,
    Recent,
    UidNext,
    UidValidity,
    Unseen,
    HighestModSequence,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Appending {
    pub folder: String,
    pub flags: FlagSet,
    pub received_at: Option<OffsetDateTime>,
    pub message: Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copying {
    pub messages: NumberSet,
    pub numbering: Numbering,
    pub folder: String,
    pub moves: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreMode {
    Replace,
    Add,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Storing {
    pub messages: NumberSet,
    pub numbering: Numbering,
    pub mode: StoreMode,
    pub flags: FlagSet,
    pub is_silent: bool,
    pub unchanged_since: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetching {
    pub messages: NumberSet,
    pub numbering: Numbering,
    pub items: Vec<FetchItem>,
    pub changed_since: Option<u64>,
    pub reports_vanished: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FetchItem {
    Uid,
    Flags,
    InternalDate,
    Size,
    Envelope,
    BodyStructure { is_extensible: bool },
    ModSequence,
    Content(ContentItem),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentItem {
    pub label: String,
    pub part: String,
    pub text: SectionText,
    pub partial: Option<Partial>,
    pub marks_as_seen: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Partial {
    pub start: u32,
    pub length: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SectionText {
    Everything,
    Header,
    Fields { names: Vec<String>, is_excluding: bool },
    Text,
    MimeHeader,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateField {
    Received,
    Sent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateRelation {
    Before,
    On,
    Since,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Criterion {
    Everything,
    Not(Box<Criterion>),
    Either(Box<Criterion>, Box<Criterion>),
    All(Vec<Criterion>),
    Messages { set: NumberSet, numbering: Numbering },
    Flag(SystemFlags),
    Keyword(String),
    LargerThan(u64),
    SmallerThan(u64),
    Date { field: DateField, relation: DateRelation, date: Date },
    Header { name: String, text: String },
    Words(String),
    ModifiedSince(u64),
}
