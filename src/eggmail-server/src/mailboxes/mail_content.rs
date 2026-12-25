#[cfg(test)]
mod tests;

use std::borrow::Cow;

use aws_lc_rs::digest::{SHA256, digest};
use bytes::Bytes;
use eggmail_mime::office_text::{OfficeTexts, is_office_file};
use eggmail_mime::{
    AddressEntry, ExtractedContent, HeaderId, HeaderList, MessageAddresses, MessageParts, MessageStructure,
    MimeMessage, date,
};
use eggmail_storage::records::{
    MailContact, MailDestination, MailDuplicateRule, MailFlags, MailMessageKind, Mailbox, NewMailMessage,
};
use eggmail_storage::rules::search_terms;
use serde::Serialize;
use time::OffsetDateTime;
use uuid::Uuid;

use super::html_text;
use crate::inbound::message_content::readable;

const MAX_READ_BODY_BYTES: usize = 256 * 1024;
const MAX_ATTACHED_TEXT_BYTES: usize = 512 * 1024;
const MAX_UNPACKED_BYTES: usize = 16 * 1024 * 1024;
const MAX_SUBJECT_CHARS: usize = 998;
const MAX_NAME_CHARS: usize = 255;
const MAX_ADDRESS_CHARS: usize = 320;
const MAX_SNIPPET_CHARS: usize = 200;
const MAX_REFERENCES: usize = 100;

#[derive(Debug, Clone)]
pub struct MailContent {
    pub raw: Bytes,
    pub sent_at: Option<OffsetDateTime>,
    pub message_id_header: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub subject: Option<String>,
    pub from_name: Option<String>,
    pub from_address: Option<String>,
    pub addresses: MessageAddresses,
    pub snippet: String,
    pub file_names: Vec<String>,
    attachment_count: i64,
    addresses_json: String,
    structure_json: String,
    digest: Vec<u8>,
    search_terms: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub destination: MailDestination,
    pub kind: MailMessageKind,
    pub flags: MailFlags,
    pub received_at: OffsetDateTime,
}

impl MailContent {
    pub fn read(raw: Bytes) -> Self {
        let message = MimeMessage::parse(&raw);
        let headers = message.headers();
        let addresses = MessageAddresses::of(headers, message.limits());
        let structure = MessageStructure::of(&message);
        let extracted = ExtractedContent::extract(&message, MAX_READ_BODY_BYTES);
        let text = readable_text(&extracted);
        let from = addresses.from.first();
        let from_name = from.and_then(|from| from.name.as_deref()).map(|name| readable(name, MAX_NAME_CHARS));
        let from_address = from.map(|from| readable(&from.address, MAX_ADDRESS_CHARS));
        let subject = extracted.subject.as_deref().map(|subject| readable(subject, MAX_SUBJECT_CHARS));
        let has_text = |text: &String| !text.is_empty();
        let attachments: Vec<_> = structure.attachments().map(|(_, attachment)| attachment).collect();
        let file_names: Vec<String> =
            attachments.iter().filter_map(|attachment| attachment.file_name.clone()).collect();
        let attached = attached_text(&message);
        let everyone = addresses.from.iter().chain(addresses.recipients());
        let searched = subject
            .as_deref()
            .into_iter()
            .chain(everyone.flat_map(texts_of))
            .chain(file_names.iter().map(String::as_str));
        Self {
            sent_at: headers.first_value(HeaderId::Date).and_then(|date| date::parse(&date)),
            message_id_header: message_ids(headers, HeaderId::MessageId).into_iter().next(),
            in_reply_to: message_ids(headers, HeaderId::InReplyTo).into_iter().next(),
            references: latest(message_ids(headers, HeaderId::References), MAX_REFERENCES),
            snippet: snippet_of(&text),
            attachment_count: attachments.iter().filter(|attachment| !attachment.is_inline).count() as i64,
            addresses_json: json_of(&addresses),
            structure_json: json_of(&structure),
            digest: digest(&SHA256, &raw).as_ref().to_vec(),
            search_terms: search_terms::of(searched.chain([&*text, attached.as_str()])),
            file_names,
            subject: subject.filter(has_text),
            from_name: from_name.filter(has_text),
            from_address: from_address.filter(has_text),
            addresses,
            raw: raw.clone(),
        }
    }

    pub fn size(&self) -> i64 {
        self.raw.len() as i64
    }

    pub fn has_attachment(&self) -> bool {
        self.attachment_count > 0
    }

    pub fn contacts(&self) -> Vec<MailContact> {
        let contact = |entry: &AddressEntry| MailContact { address: entry.address.clone(), name: entry.name.clone() };
        self.addresses.recipients().map(contact).collect()
    }

    pub fn for_mailbox(&self, id: Uuid, mailbox: &Mailbox, placement: Placement) -> NewMailMessage {
        NewMailMessage {
            id,
            tenant_id: mailbox.tenant_id,
            mailbox_id: mailbox.id,
            destination: placement.destination,
            kind: placement.kind,
            received_at: placement.received_at,
            sent_at: self.sent_at,
            message_id_header: self.message_id_header.clone(),
            in_reply_to: self.in_reply_to.clone(),
            references: self.references.clone(),
            subject: self.subject.clone(),
            from_name: self.from_name.clone(),
            from_address: self.from_address.clone(),
            addresses_json: self.addresses_json.clone(),
            snippet: self.snippet.clone(),
            flags: placement.flags,
            keywords: Vec::new(),
            attachment_count: self.attachment_count,
            structure_json: self.structure_json.clone(),
            verdict_json: None,
            outbound_message_id: None,
            delivery_json: None,
            raw: self.raw.clone(),
            object_key: None,
            size: self.size(),
            digest: self.digest.clone(),
            search_terms: self.search_terms.clone(),
            quota_bytes: None,
            duplicate_rule: MailDuplicateRule::KeepBoth,
            written_to: Vec::new(),
        }
    }
}

pub fn message_ids(headers: &HeaderList<'_>, header: HeaderId) -> Vec<String> {
    let Some(value) = headers.first_value(header) else {
        return Vec::new();
    };
    let mut ids = Vec::new();
    let mut rest = value.as_ref();
    while let Some(start) = rest.find('<') {
        let Some(length) = rest[start..].find('>') else {
            break;
        };
        ids.push(rest[start..=start + length].split_whitespace().collect());
        rest = &rest[start + length + 1..];
    }

    if ids.is_empty() {
        ids.extend(value.split_whitespace().next().map(str::to_owned));
    }

    ids
}

pub fn json_of(value: &impl Serialize) -> String {
    serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned())
}

fn latest(mut ids: Vec<String>, max: usize) -> Vec<String> {
    ids.split_off(ids.len().saturating_sub(max))
}

fn texts_of(entry: &AddressEntry) -> impl Iterator<Item = &str> {
    entry.name.as_deref().into_iter().chain([entry.address.as_str()])
}

fn readable_text<'c>(content: &'c ExtractedContent<'_>) -> Cow<'c, str> {
    let written = content.text_body.as_deref().filter(|text| !text.trim().is_empty());
    match (written, content.html_body.as_deref()) {
        (Some(text), _) => Cow::Borrowed(text),
        (None, Some(html)) => Cow::Owned(html_text::text_of(html)),
        (None, None) => Cow::Borrowed(""),
    }
}

fn attached_text(message: &MimeMessage<'_>) -> String {
    let (mut text, mut office) = (String::new(), OfficeTexts::new(MAX_UNPACKED_BYTES));
    for part in MessageParts::of(message).attachments {
        let left = MAX_ATTACHED_TEXT_BYTES.saturating_sub(text.len());
        if left == 0 {
            break;
        }

        let file_name = part.file_name().unwrap_or_default();
        let content_type = part.content_type();
        if is_office_file(&file_name) {
            text.push_str(&office.text_of(&part.decoded_body(), left));
        } else if content_type.matches("text", "html") {
            text.push_str(&html_text::text_of(&part.text(left).text));
        } else if content_type.is_text() || file_name.to_ascii_lowercase().ends_with(".csv") {
            text.push_str(&part.text(left).text);
        }

        text.push(' ');
    }

    text
}

fn snippet_of(text: &str) -> String {
    let is_new = |line: &&str| !line.trim_start().starts_with('>');
    let mut snippet = String::new();
    let mut length = 0;
    for word in text.lines().filter(is_new).flat_map(str::split_whitespace) {
        if length > 0 {
            snippet.push(' ');
        }

        snippet.push_str(word);
        length += word.chars().count() + 1;
        if length >= MAX_SNIPPET_CHARS {
            break;
        }
    }

    readable(&snippet, MAX_SNIPPET_CHARS)
}
