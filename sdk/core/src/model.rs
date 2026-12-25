use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    Read,
    Send,
    Manage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum FolderRole {
    Inbox,
    Sent,
    Drafts,
    Archive,
    Spam,
    Trash,
    Snoozed,
    Scheduled,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum MessageKind {
    Received,
    Sent,
    Draft,
    Imported,
    Notice,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Sending,
    Queued,
    Delayed,
    Delivered,
    PartlyDelivered,
    Failed,
    #[serde(other)]
    Other,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Mailbox {
    pub id: String,
    pub address: String,
    pub display_name: String,
    #[serde(default)]
    pub aliases: Vec<String>,
    pub permission: Permission,
    #[serde(default)]
    pub is_shared: bool,
    pub status: String,
    #[serde(default)]
    pub quota_bytes: i64,
    #[serde(default)]
    pub used_bytes: i64,
    #[serde(default)]
    pub unseen_count: i64,
    pub change_sequence: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Folder {
    pub id: String,
    pub role: Option<FolderRole>,
    pub name: String,
    #[serde(default)]
    pub message_count: i64,
    #[serde(default)]
    pub unseen_count: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Person {
    #[serde(default)]
    pub name: Option<String>,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct MessageSummary {
    pub id: String,
    pub thread_id: String,
    pub folder_id: String,
    pub kind: MessageKind,
    pub received_at: String,
    #[serde(default)]
    pub sent_at: Option<String>,
    #[serde(default)]
    pub subject: Option<String>,
    #[serde(default)]
    pub from: Option<Person>,
    #[serde(default)]
    pub recipients: Vec<Person>,
    #[serde(default)]
    pub recipient_count: i64,
    #[serde(default)]
    pub snippet: String,
    #[serde(default)]
    pub size: i64,
    pub is_seen: bool,
    pub is_flagged: bool,
    #[serde(default)]
    pub is_answered: bool,
    #[serde(default)]
    pub is_forwarded: bool,
    #[serde(default)]
    pub is_draft: bool,
    #[serde(default)]
    pub attachment_count: i64,
    #[serde(default)]
    pub delivery_state: Option<DeliveryState>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub is_external: bool,
    pub change_sequence: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub section: String,
    #[serde(default)]
    pub file_name: Option<String>,
    pub content_type: String,
    pub size: i64,
    #[serde(default)]
    pub is_inline: bool,
    #[serde(default)]
    pub content_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Unsubscribe {
    #[serde(default)]
    pub is_one_click: bool,
    #[serde(default)]
    pub mailto: Option<String>,
    #[serde(default)]
    pub page: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, uniffi::Record)]
#[serde(rename_all = "camelCase")]
pub struct Message {
    #[serde(flatten)]
    pub summary: MessageSummary,
    #[serde(default)]
    pub reply_to: Vec<Person>,
    #[serde(default)]
    pub to: Vec<Person>,
    #[serde(default)]
    pub cc: Vec<Person>,
    #[serde(default)]
    pub bcc: Vec<Person>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub html: Option<String>,
    #[serde(default)]
    pub is_truncated: bool,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub receipt_asked_by: Option<String>,
    #[serde(default)]
    pub unsubscribe: Option<Unsubscribe>,
    #[serde(default)]
    pub has_invitation: bool,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Conversation {
    pub id: String,
    pub mailbox_id: String,
    pub folder_id: String,
    pub message_count: i64,
    pub unseen_count: i64,
    pub is_flagged: bool,
    pub has_draft: bool,
    pub has_attachment: bool,
    pub participants: Vec<Person>,
    pub latest: MessageSummary,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ConversationPage {
    pub conversations: Vec<Conversation>,
    pub has_more: bool,
    pub is_loaded: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ListFilter {
    All,
    Unread,
    Flagged,
    Attachments,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SearchResults {
    pub messages: Vec<MessageSummary>,
    pub is_from_server: bool,
}
