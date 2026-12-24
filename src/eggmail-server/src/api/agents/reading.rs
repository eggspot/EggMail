use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::{ids, timestamps};
use eggmail_mcp::tools::{GetAttachment, ListMailboxes, ReadThread, SearchMessages};
use eggmail_mcp::{ContentBlock, ResourceContents};
use eggmail_mime::structure::find_part;
use eggmail_mime::{AddressEntry, AttachmentInfo, ExtractedContent, MimeMessage};
use eggmail_storage::records::{
    MailFlags, MailFolder, MailFolderRole, MailMessage, MailQuery, Mailbox, MailboxPermission, MailboxStatus,
};
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{AgentCall, ToolAnswer, told};
use crate::api::Api;
use crate::api::background::run_where_it_fits;
use crate::api::errors::ApiError;
use crate::api::mail::access::folders_of;
use crate::api::mail::attachments::{AttachmentAnswer, attachments_of};
use crate::api::mail::draft_state::written;
use crate::api::mail::messages::raw_of;
use crate::api::mail::search::{MAX_SEARCH_CHARS, messages_found};
use crate::api::mail::search_text::SearchText;
use crate::api::mail::summaries::{addresses_of, delivery_of};
use crate::api::query::parse_id;
use crate::api::text::is_longer_than;
use crate::mailboxes::received_verdict::ReceivedVerdict;
use crate::mailboxes::visible_text::{first_chars, visible_text, without_invisible};

const DEFAULT_FOUND: usize = 20;
const MAX_FOUND: usize = 50;
const SHOWN_FOLDERS: usize = 100;
const SHOWN_RECIPIENTS: usize = 10;
const MAX_READ_MESSAGES: usize = 50;
const MAX_MESSAGE_CHARS: usize = 20_000;
const MAX_THREAD_CHARS: usize = 100_000;
const MAX_BODY_BYTES: usize = 1024 * 1024;
const MAX_TEXT_FILE_BYTES: usize = 100 * 1024;
const MAX_FILE_BYTES: usize = 5 * 1024 * 1024;
const SHOWN_PICTURES: [&str; 4] = ["image/png", "image/jpeg", "image/gif", "image/webp"];
const TEXTS_BY_ANOTHER_NAME: [&str; 5] =
    ["application/json", "application/xml", "application/x-yaml", "application/yaml", "message/rfc822"];

#[derive(Serialize)]
struct MailboxesAnswer {
    mailboxes: Vec<UsableMailbox>,
    may_send_to: &'static str,
    messages_left_to_send_today: i64,
}

#[derive(Serialize)]
struct UsableMailbox {
    address: String,
    id: String,
    name: String,
    unread: i64,
    may_draft: bool,
    may_organize: bool,
    may_send: &'static str,
    folders: Vec<UsableFolder>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
}

#[derive(Serialize)]
struct UsableFolder {
    name: String,
    unread: i64,
}

#[derive(Serialize)]
struct FoundAnswer {
    messages: Vec<FoundMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

#[derive(Serialize)]
struct FoundMessage {
    message_id: String,
    thread_id: String,
    folder: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
    received_at: String,
    from: Option<String>,
    to: Vec<String>,
    subject: String,
    preview: String,
    is_unread: bool,
    #[serde(skip_serializing_if = "is_false")]
    is_flagged: bool,
    #[serde(skip_serializing_if = "is_false")]
    is_draft: bool,
    #[serde(skip_serializing_if = "is_zero")]
    attachment_count: i64,
}

#[derive(Serialize)]
struct ThreadAnswer {
    thread_id: String,
    #[serde(skip_serializing_if = "is_zero")]
    earlier_messages_left_out: i64,
    messages: Vec<ReadMessage>,
}

#[derive(Serialize)]
pub(super) struct ReadMessage {
    message_id: String,
    thread_id: String,
    folder: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    labels: Vec<String>,
    received_at: String,
    from: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    reply_to: Vec<String>,
    to: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    cc: Vec<String>,
    subject: String,
    text: String,
    #[serde(skip_serializing_if = "is_false")]
    is_text_cut: bool,
    #[serde(skip_serializing_if = "is_false")]
    is_draft: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    attachments: Vec<AttachedFile>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sender_checks: Option<SenderChecks>,
    #[serde(skip_serializing_if = "Option::is_none")]
    delivery: Option<&'static str>,
}

#[derive(Serialize)]
struct AttachedFile {
    section: String,
    file_name: Option<String>,
    content_type: String,
    size: usize,
}

#[derive(Serialize)]
struct SenderChecks {
    dmarc: String,
    spf: String,
    dkim: String,
}

enum Opened {
    Text { text: String, is_cut: bool },
    Picture(Vec<u8>),
    File(Vec<u8>),
}

struct OpenedFile {
    file_name: Option<String>,
    content_type: String,
    size: usize,
    content: Opened,
}

#[derive(Serialize)]
struct FileAnswer<'a> {
    file_name: Option<&'a str>,
    content_type: &'a str,
    size: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "is_false")]
    is_text_cut: bool,
}

pub(super) struct ShownNames {
    folders: HashMap<Uuid, String>,
    labels: HashMap<String, String>,
}

impl ShownNames {
    pub(super) async fn of(api: &Api, mailbox_id: Uuid, folders: &[MailFolder]) -> Result<Self, ApiError> {
        let labels = api.storage.mail.labels(mailbox_id).await?;
        Ok(Self {
            folders: folders.iter().map(|folder| (folder.id, name_of(folder))).collect(),
            labels: labels.into_iter().map(|label| (label.keyword, label.name)).collect(),
        })
    }

    fn folder(&self, folder_id: Uuid) -> String {
        self.folders.get(&folder_id).cloned().unwrap_or_default()
    }

    fn labels(&self, message: &MailMessage) -> Vec<String> {
        message.keywords.split_whitespace().filter_map(|keyword| self.labels.get(keyword).cloned()).collect()
    }
}

impl From<AttachmentAnswer> for AttachedFile {
    fn from(attachment: AttachmentAnswer) -> Self {
        Self {
            section: attachment.section,
            file_name: attachment.file_name,
            content_type: attachment.content_type,
            size: attachment.size,
        }
    }
}

impl AgentCall<'_> {
    pub(super) async fn list_mailboxes(&mut self, ListMailboxes {}: ListMailboxes) -> ToolAnswer {
        let connection = &self.caller.connection;
        let mut mailboxes = Vec::new();
        for membership in self.memberships().await? {
            let (mailbox, permission) = (membership.mailbox, membership.permission);
            let may_change = permission.includes(MailboxPermission::Send) && mailbox.status == MailboxStatus::Active;
            let folders = folders_of(self.api, &mailbox).await?;
            let labels = self.api.storage.mail.labels(mailbox.id).await?;
            let inbox = folders.iter().find(|folder| folder.role == MailFolderRole::Inbox);
            mailboxes.push(UsableMailbox {
                id: ids::compact(mailbox.id),
                unread: inbox.map_or(0, |inbox| inbox.unseen_count),
                may_draft: may_change && connection.can_draft,
                may_organize: may_change && connection.can_organize,
                may_send: if may_change { connection.send_mode.name() } else { "never" },
                folders: folders.iter().take(SHOWN_FOLDERS).map(usable_folder).collect(),
                labels: labels.into_iter().map(|label| label.name).collect(),
                address: mailbox.address,
                name: mailbox.display_name,
            });
        }

        let sent = connection.sent_on(self.api.clock.now());
        told(&MailboxesAnswer {
            mailboxes,
            may_send_to: connection.recipient_rule.name(),
            messages_left_to_send_today: (connection.daily_send_limit - sent).max(0),
        })
    }

    pub(super) async fn search_messages(&mut self, arguments: SearchMessages) -> ToolAnswer {
        let open = self.open(arguments.mailbox.as_deref(), MailboxPermission::Read).await?;
        let text = arguments.query.unwrap_or_default();
        self.note.text("query", &text);
        if is_longer_than(&text, MAX_SEARCH_CHARS) {
            return Err(ApiError::invalid("query", format!("At most {MAX_SEARCH_CHARS} characters.")));
        }

        let (query, place) = SearchText::parse(&text).into_query();
        let limit = arguments.limit.map_or(DEFAULT_FOUND, |limit| (limit as usize).clamp(1, MAX_FOUND));
        let cursor = arguments.cursor.filter(|cursor| !cursor.is_empty());
        let query = MailQuery { limit, cursor, ..query };
        let page = messages_found(self.api, &open.mailbox, query, place).await?;
        self.note.count("found", page.items.len());
        let folders = folders_of(self.api, &open.mailbox).await?;
        let names = ShownNames::of(self.api, open.mailbox.id, &folders).await?;
        let messages = page.items.iter().map(|message| found_message(message, &names)).collect();
        told(&FoundAnswer { messages, next_cursor: page.next_cursor })
    }

    pub(super) async fn read_thread(&mut self, arguments: ReadThread) -> ToolAnswer {
        let open = self.open(arguments.mailbox.as_deref(), MailboxPermission::Read).await?;
        let thread_id = required_id("thread_id", arguments.thread_id.as_deref())?;
        let folders = folders_of(self.api, &open.mailbox).await?;
        let messages = self.shown_thread(&open.mailbox, thread_id, &folders).await?;
        let total = messages.len();
        let names = ShownNames::of(self.api, open.mailbox.id, &folders).await?;
        let mut read = Vec::new();
        let mut remaining = MAX_THREAD_CHARS;
        for message in messages.into_iter().rev().take(MAX_READ_MESSAGES) {
            if remaining == 0 {
                break;
            }

            if let Some(message) = self.read_message(message, &names, remaining.min(MAX_MESSAGE_CHARS)).await? {
                remaining = remaining.saturating_sub(message.text.chars().count());
                read.push(message);
            }
        }

        read.reverse();
        if let Some(first) = read.first() {
            self.note.text("subject", &first.subject);
        }

        let earlier_messages_left_out = (total - read.len()) as i64;
        told(&ThreadAnswer { thread_id: ids::compact(thread_id), earlier_messages_left_out, messages: read })
    }

    async fn shown_thread(
        &self,
        mailbox: &Mailbox,
        thread_id: Uuid,
        folders: &[MailFolder],
    ) -> Result<Vec<MailMessage>, ApiError> {
        let messages = self.api.storage.mail.thread_messages(mailbox.id, thread_id).await?;
        if messages.is_empty() {
            return Err(ApiError::invalid("thread_id", "The mailbox has no such conversation."));
        }

        let is_discarded = |message: &MailMessage| {
            folders.iter().any(|folder| folder.id == message.folder_id && folder.role.discards_mail())
        };
        if messages.iter().all(is_discarded) {
            return Ok(messages);
        }

        Ok(messages.into_iter().filter(|message| !is_discarded(message)).collect())
    }

    pub(super) async fn read_message(
        &self,
        message: MailMessage,
        names: &ShownNames,
        max_chars: usize,
    ) -> Result<Option<ReadMessage>, ApiError> {
        let Some(raw) = raw_of(self.api, message.mailbox_id, message.id).await? else {
            return Ok(None);
        };
        let (folder, labels) = (names.folder(message.folder_id), names.labels(&message));
        let now = self.api.clock.now();
        run_where_it_fits(raw.len(), move || {
            let read = read_message(message, &raw, max_chars, now);
            Ok(Some(ReadMessage { folder, labels, ..read }))
        })
        .await
    }

    pub(super) async fn get_attachment(&mut self, arguments: GetAttachment) -> ToolAnswer {
        let open = self.open(arguments.mailbox.as_deref(), MailboxPermission::Read).await?;
        let message_id = required_id("message_id", arguments.message_id.as_deref())?;
        let section = arguments.section.unwrap_or_default().trim().to_owned();
        let raw = raw_of(self.api, open.mailbox.id, message_id).await?;
        let raw = raw.ok_or_else(|| ApiError::invalid("message_id", "The mailbox has no such message."))?;
        let place = format!("attachment://{}/{section}", ids::compact(message_id));
        let file = run_where_it_fits(raw.len(), move || opened_file(&raw, &section)).await?;
        self.note.text("file", file.file_name.as_deref().unwrap_or(&file.content_type));
        let (text, is_text_cut) = match &file.content {
            Opened::Text { text, is_cut } => (Some(text.as_str()), *is_cut),
            Opened::Picture(_) | Opened::File(_) => (None, false),
        };
        let mut answer = told(&FileAnswer {
            file_name: file.file_name.as_deref(),
            content_type: &file.content_type,
            size: file.size,
            text,
            is_text_cut,
        })?;
        match &file.content {
            Opened::Text { .. } => {}
            Opened::Picture(bytes) => answer.push(ContentBlock::image(STANDARD.encode(bytes), &file.content_type)),
            Opened::File(bytes) => {
                let contents = ResourceContents::blob(STANDARD.encode(bytes), place);
                answer.push(ContentBlock::resource(contents.with_mime_type(&file.content_type)));
            }
        }

        Ok(answer)
    }
}

pub(super) fn required_id(name: &'static str, text: Option<&str>) -> Result<Uuid, ApiError> {
    let id = text.and_then(|text| parse_id(text.trim()));
    id.ok_or_else(|| ApiError::invalid(name, "Give the id exactly as an earlier answer had it."))
}

fn name_of(folder: &MailFolder) -> String {
    match folder.role {
        MailFolderRole::None => folder.name.clone(),
        role => role.name().to_owned(),
    }
}

fn usable_folder(folder: &MailFolder) -> UsableFolder {
    UsableFolder { name: name_of(folder), unread: folder.unseen_count }
}

fn found_message(message: &MailMessage, names: &ShownNames) -> FoundMessage {
    let is = |flag| message.flags.contains(flag);
    let addresses = addresses_of(message);
    FoundMessage {
        message_id: ids::compact(message.id),
        thread_id: ids::compact(message.thread_id),
        folder: names.folder(message.folder_id),
        labels: names.labels(message),
        received_at: timestamps::iso_milliseconds(message.received_at),
        from: sender_of(message),
        to: addresses.recipients().take(SHOWN_RECIPIENTS).map(written_address).collect(),
        subject: subject_of(message),
        preview: without_invisible(&message.snippet),
        is_unread: !is(MailFlags::SEEN),
        is_flagged: is(MailFlags::FLAGGED),
        is_draft: is(MailFlags::DRAFT),
        attachment_count: message.attachment_count,
    }
}

fn read_message(message: MailMessage, raw: &[u8], max_chars: usize, now: OffsetDateTime) -> ReadMessage {
    let parsed = MimeMessage::parse(raw);
    let content = ExtractedContent::extract(&parsed, MAX_BODY_BYTES);
    let (text, is_cut) = first_chars(visible_text(&content), max_chars);
    let addresses = addresses_of(&message);
    let written = |entries: &[AddressEntry]| entries.iter().map(written_address).collect::<Vec<_>>();
    let checks = message.verdict_json.as_deref().map(|json| ReceivedVerdict::of_json(Some(json)));
    ReadMessage {
        message_id: ids::compact(message.id),
        thread_id: ids::compact(message.thread_id),
        folder: String::new(),
        labels: Vec::new(),
        received_at: timestamps::iso_milliseconds(message.received_at),
        from: sender_of(&message),
        reply_to: written(&addresses.reply_to),
        to: written(&addresses.to),
        cc: written(&addresses.cc),
        subject: subject_of(&message),
        is_text_cut: is_cut || content.is_truncated(),
        text,
        is_draft: message.flags.contains(MailFlags::DRAFT),
        attachments: attachments_of(&parsed).into_iter().map(AttachedFile::from).collect(),
        sender_checks: checks.map(|checks| SenderChecks { dmarc: checks.dmarc, spf: checks.spf, dkim: checks.dkim }),
        delivery: delivery_of(&message, now).map(|delivery| delivery.state),
    }
}

pub(super) fn subject_of(message: &MailMessage) -> String {
    without_invisible(message.subject.as_deref().unwrap_or_default())
}

fn sender_of(message: &MailMessage) -> Option<String> {
    let address = message.from_address.clone()?;
    Some(written_address(&AddressEntry { name: message.from_name.clone(), address }))
}

pub(super) fn written_address(entry: &AddressEntry) -> String {
    let name = entry.name.as_deref().map(without_invisible).filter(|name| !name.is_empty());
    written(&AddressEntry { name, address: without_invisible(&entry.address) })
}

fn opened_file(raw: &[u8], section: &str) -> Result<OpenedFile, ApiError> {
    let message = MimeMessage::parse(raw);
    let part = find_part(&message, section).filter(|part| !part.is_multipart());
    let part = part.ok_or_else(|| ApiError::invalid("section", "The message has no such attachment."))?;
    let info = AttachmentInfo::of(part);
    let content_type = info.content_type.to_ascii_lowercase();
    let content = if part.content_type().is_text() {
        let decoded = part.text(MAX_TEXT_FILE_BYTES);
        Opened::Text { text: without_invisible(&decoded.text), is_cut: decoded.truncated }
    } else if is_text_by_another_name(&content_type) {
        let bytes = part.decoded_body();
        let shown = &bytes[..bytes.len().min(MAX_TEXT_FILE_BYTES)];
        let text = without_invisible(&String::from_utf8_lossy(shown));
        Opened::Text { text, is_cut: shown.len() < bytes.len() }
    } else {
        let bytes = part.decoded_body().into_owned();
        if bytes.len() > MAX_FILE_BYTES {
            let detail = format!(
                "The attachment has {} bytes, more than the {MAX_FILE_BYTES} an AI can be given. The owner can open it \
                 in the webmail.",
                bytes.len()
            );
            return Err(ApiError::too_large(detail));
        }

        if SHOWN_PICTURES.contains(&content_type.as_str()) { Opened::Picture(bytes) } else { Opened::File(bytes) }
    };
    let file_name = info.file_name.as_deref().map(without_invisible);
    Ok(OpenedFile { file_name, content_type, size: info.size, content })
}

fn is_text_by_another_name(content_type: &str) -> bool {
    TEXTS_BY_ANOTHER_NAME.contains(&content_type)
        || (content_type.starts_with("application/")
            && ["+json", "+xml"].iter().any(|suffix| content_type.ends_with(suffix)))
}

fn is_false(value: &bool) -> bool {
    !value
}

fn is_zero(value: &i64) -> bool {
    *value == 0
}
