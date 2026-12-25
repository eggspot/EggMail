use serde::{Deserialize, Serialize};

use crate::model::{Folder, Mailbox, MessageSummary};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Header {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Request {
    pub id: u64,
    pub method: String,
    pub path: String,
    pub headers: Vec<Header>,
    pub body: Option<String>,
    pub file: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Answer {
    pub status: u16,
    pub body: String,
    pub retry_after_seconds: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Event {
    MailboxesChanged,
    FoldersChanged { mailbox_id: String },
    MessagesChanged { mailbox_id: String },
    MessageLoaded { mailbox_id: String, message_id: String },
    MessageGone { mailbox_id: String, message_id: String },
    OutboxChanged { mailbox_id: String },
    ChangeRefused { mailbox_id: String, problem: Problem },
    SearchFinished { mailbox_id: String, text: String },
    CallFinished { call_id: u64, status: u16, body: String },
    ResourceLoaded { path: String },
    TokenRefused,
    ConnectionChanged { is_online: bool },
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Problem {
    pub status: u16,
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Announced {
    pub mailbox_id: String,
    pub change_sequence: i64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Listing<T> {
    pub items: Vec<T>,
    #[serde(default)]
    pub next_cursor: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangesPage {
    pub next_since: i64,
    #[serde(default)]
    pub has_more: bool,
    #[serde(default)]
    pub needs_resync: bool,
    #[serde(default)]
    pub folders: Vec<Folder>,
    #[serde(default)]
    pub messages: Vec<MessageSummary>,
    #[serde(default)]
    pub removals: Vec<Removal>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Removal {
    pub message_id: String,
    pub folder_id: String,
    #[serde(default)]
    pub was_moved: bool,
    #[serde(default)]
    pub change_sequence: i64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ThreadAnswer {
    pub messages: Vec<MessageSummary>,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ChangedAnswer {
    pub changed: Vec<ChangedMessage>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChangedMessage {
    pub id: String,
    pub folder_id: String,
    pub is_seen: bool,
    pub is_flagged: bool,
    #[serde(default)]
    pub keywords: Vec<String>,
    pub change_sequence: i64,
}

#[derive(Debug, Deserialize)]
pub(crate) struct Made {
    pub id: Option<String>,
}

pub(crate) type MailboxListing = Listing<Mailbox>;

impl Answer {
    pub(crate) fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub(crate) fn is_passing(&self) -> bool {
        matches!(self.status, 0 | 408 | 425 | 429) || self.status >= 500
    }

    pub(crate) fn problem(&self) -> Problem {
        let read = serde_json::from_str::<Problem>(&self.body);
        let read = read.or_else(|_| {
            serde_json::from_str::<serde_json::Value>(&self.body).map(|body| Problem {
                status: self.status,
                reason: body["reason"].as_str().map(str::to_owned),
                detail: body["detail"].as_str().map(str::to_owned),
            })
        });
        Problem { status: self.status, ..read.unwrap_or_default() }
    }
}

pub(crate) fn encoded(value: &str) -> String {
    let mut text = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            text.push(char::from(byte));
        } else {
            text.push_str(&format!("%{byte:02X}"));
        }
    }

    text
}
