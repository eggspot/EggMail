use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::EmailAddress;
use eggmail_core::clock::Clock;
use eggmail_core::email_address::is_valid_host_name;
use eggmail_mime::{Attachment, Mailbox, MessageBuilder, MessageBuilderOptions, MimeError};
use serde::Deserialize;

use super::errors::{ApiError, FieldErrors};
use super::json::{Base64Bytes, Members};
use super::text::{has_unsafe_character, is_blank, is_longer_than};
use crate::settings::Settings;

pub const MAX_LINE_CHARS: usize = 998;
const MAX_TAG_CHARS: usize = 64;
const MAX_FILE_NAME_CHARS: usize = 255;
const MAX_CONTENT_ID_CHARS: usize = 255;
const MAX_SHOWN_NAME_CHARS: usize = 64;
pub const INVALID_ADDRESS: &str = "Not a valid email address (Name <user@example.com> or user@example.com).";
const DEFAULT_CONTENT_TYPE: &str = "application/octet-stream";

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SendRequest {
    pub from: Option<String>,
    pub to: Option<Vec<String>>,
    pub cc: Option<Vec<String>>,
    pub bcc: Option<Vec<String>>,
    pub reply_to: Option<String>,
    pub subject: Option<String>,
    pub text: Option<String>,
    pub html: Option<String>,
    pub headers: Option<Members<Option<String>>>,
    pub attachments: Option<Vec<AttachmentRequest>>,
    pub store_attachments: Option<bool>,
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub one_click_unsubscribe: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AttachmentRequest {
    pub filename: Option<String>,
    pub content_type: Option<String>,
    pub content: Option<Base64Bytes>,
    pub content_id: Option<String>,
}

#[derive(Debug)]
pub struct ComposedMessage {
    pub content: Bytes,
    pub envelope: Envelope,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    pub from: EmailAddress,
    pub recipients: Vec<EmailAddress>,
}

impl Envelope {
    pub fn distinct_recipients(&self) -> usize {
        self.recipients.iter().collect::<HashSet<_>>().len()
    }

    fn is_international(&self) -> bool {
        self.from.is_international() || self.recipients.iter().any(EmailAddress::is_international)
    }
}

pub fn compose(request: SendRequest, settings: &Settings, clock: Arc<dyn Clock>) -> Result<ComposedMessage, ApiError> {
    let mut errors = FieldErrors::default();
    let from = required_mailbox(request.from.as_deref(), "from", &mut errors);
    let to = required_mailboxes(request.to.as_deref(), "to", &mut errors);
    let cc = mailboxes(request.cc.as_deref().unwrap_or_default(), "cc", &mut errors);
    let bcc = mailboxes(request.bcc.as_deref().unwrap_or_default(), "bcc", &mut errors);
    let reply_to = optional_mailbox(request.reply_to.as_deref(), "reply_to", &mut errors);
    let (total, max_recipients) = (to.len() + cc.len() + bcc.len(), settings.smtp.max_recipients);
    if total > max_recipients {
        errors.add("to", format!("At most {max_recipients} recipients are allowed in total (got {total})."));
    }

    check_subject(request.subject.as_deref(), &mut errors);
    let (text, html) = (without_empty(request.text), without_empty(request.html));
    if text.is_none() && html.is_none() {
        errors.add("text", "Provide a text or an html body.");
    }

    let tags = request.tags.unwrap_or_default();
    check_tags(&tags, settings.api.max_tags, &mut errors);
    let envelope = from.as_ref().and_then(Mailbox::address).map(|from| Envelope {
        from: from.clone(),
        recipients: to.iter().chain(&cc).chain(&bcc).filter_map(Mailbox::address).cloned().collect(),
    });
    let is_international = envelope.as_ref().is_some_and(Envelope::is_international)
        || reply_to.as_ref().and_then(Mailbox::address).is_some_and(EmailAddress::is_international);
    let from_domain = from.as_ref().and_then(Mailbox::domain);
    let mut builder = builder_for(from_domain, is_international, settings, clock);
    builder.from = from;
    builder.to = to;
    builder.cc = cc;
    builder.bcc = bcc;
    builder.reply_to.extend(reply_to);
    builder.subject = request.subject;
    add_headers(&mut builder, request.headers, settings.api.max_custom_headers, &mut errors);
    let attachments = request.attachments.unwrap_or_default();
    builder.attachments = usable_attachments(attachments, settings.api.max_attachments, &mut errors);
    let Some(envelope) = envelope else {
        errors.check()?;
        return Err(ApiError::invalid("from", "A valid email address is required."));
    };
    errors.check()?;

    let attached: usize = builder.attachments.iter().map(|attachment| attachment.content().len()).sum();
    let written = text.as_ref().map_or(0, String::len) + html.as_ref().map_or(0, String::len);
    check_size(attached + written, settings)?;
    builder.text_body = text;
    builder.html_body = html;
    let content = builder.build().map_err(|error| ApiError::invalid("$", error.to_string()))?.content;
    check_size(content.len(), settings)?;
    Ok(ComposedMessage { content: content.into(), envelope, tags })
}

pub fn builder_for(
    from_domain: Option<&str>,
    allow_utf8_headers: bool,
    settings: &Settings,
    clock: Arc<dyn Clock>,
) -> MessageBuilder {
    let message_id_domain = from_domain.filter(|domain| is_valid_host_name(domain)).unwrap_or(&settings.host_name);
    MessageBuilder::new(MessageBuilderOptions {
        message_id_domain: message_id_domain.to_owned(),
        clock,
        allow_utf8_headers,
        ..MessageBuilderOptions::default()
    })
}

pub fn check_size(bytes: usize, settings: &Settings) -> Result<(), ApiError> {
    let largest = settings.smtp.max_message_size;
    if bytes as u64 > largest {
        return Err(ApiError::too_large(format!("The message is larger than the allowed {largest} bytes.")));
    }

    Ok(())
}

pub fn read_envelope(
    from: Option<&str>,
    to: Option<&[String]>,
    max_recipients: usize,
    mut errors: FieldErrors,
) -> Result<Envelope, ApiError> {
    let from = required_mailbox(from, "from", &mut errors);
    let recipients = required_mailboxes(to, "to", &mut errors);
    let count = recipients.len();
    if count > max_recipients {
        errors.add("to", format!("At most {max_recipients} recipients are allowed (got {count})."));
    }

    errors.check()?;
    let from = from.as_ref().and_then(Mailbox::address).cloned();
    let from = from.ok_or_else(|| ApiError::invalid("from", "A valid email address is required."))?;
    Ok(Envelope { from, recipients: recipients.iter().filter_map(Mailbox::address).cloned().collect() })
}

fn check_subject(subject: Option<&str>, errors: &mut FieldErrors) {
    match subject.filter(|subject| !is_blank(Some(subject))) {
        Some(subject) => check_subject_text(subject, errors),
        None => errors.add("subject", "A subject is required."),
    }
}

pub fn check_subject_text(subject: &str, errors: &mut FieldErrors) {
    if subject.contains(['\r', '\n', '\0']) {
        errors.add("subject", "The subject must not contain line breaks.");
    } else if is_longer_than(subject, MAX_LINE_CHARS) {
        errors.add("subject", format!("At most {MAX_LINE_CHARS} characters."));
    }
}

fn check_tags(tags: &[String], max_tags: usize, errors: &mut FieldErrors) {
    if tags.len() > max_tags {
        errors.add("tags", format!("At most {max_tags} tags."));
    }

    for (index, tag) in tags.iter().enumerate() {
        if is_blank(Some(tag)) || is_longer_than(tag, MAX_TAG_CHARS) || has_unsafe_character(tag) {
            errors.add(format!("tags[{index}]"), "A tag is 1 to 64 characters without control characters.");
        }
    }
}

fn add_headers(
    builder: &mut MessageBuilder,
    headers: Option<Members<Option<String>>>,
    max_headers: usize,
    errors: &mut FieldErrors,
) {
    let headers = headers.map(|Members(headers)| headers).unwrap_or_default();
    if headers.len() > max_headers {
        errors.add("headers", format!("At most {max_headers} custom headers."));
        return;
    }

    for (name, value) in headers {
        let shown = || printable(&name);
        let problem = match value.map(|value| builder.add_header(&name, &value)) {
            Some(Ok(())) => continue,
            None => format!("Header '{}' needs a text value.", shown()),
            Some(Err(MimeError::HeaderInjection(_))) => format!(
                "Header '{}' contains characters that are not allowed (a control character other than tab, or a line \
                 separator).",
                shown()
            ),
            Some(Err(MimeError::CannotBuild(problem))) => problem,
        };
        errors.add("headers", problem);
    }
}

fn usable_attachments(
    requests: Vec<AttachmentRequest>,
    max_attachments: usize,
    errors: &mut FieldErrors,
) -> Vec<Attachment> {
    if requests.len() > max_attachments {
        errors.add("attachments", format!("At most {max_attachments} attachments."));
        return Vec::new();
    }

    let numbered = requests.into_iter().enumerate();
    numbered.filter_map(|(index, request)| usable_attachment(index, request, errors)).collect()
}

fn usable_attachment(index: usize, request: AttachmentRequest, errors: &mut FieldErrors) -> Option<Attachment> {
    let at = |member: &str| format!("attachments[{index}].{member}");
    let file_name = request.filename.unwrap_or_default();
    let has_name = if is_blank(Some(&file_name)) || is_longer_than(&file_name, MAX_FILE_NAME_CHARS) {
        errors.add(at("filename"), "A file name of 1 to 255 characters is required.");
        false
    } else if has_unsafe_character(&file_name) {
        let problem = "A file name without control characters or text direction overrides is required.";
        errors.add(at("filename"), problem);
        false
    } else {
        true
    };
    let content = request.content.map(|Base64Bytes(content)| content).unwrap_or_default();
    if content.is_empty() {
        errors.add(at("content"), "Base64 content is required.");
    }

    if request.content_id.as_deref().is_some_and(|id| !is_content_id(id)) {
        errors.add(at("content_id"), "A Content-ID without spaces or angle brackets.");
    }

    if !has_name || content.is_empty() {
        return None;
    }

    let content_type = request.content_type.filter(|content_type| !is_blank(Some(content_type)));
    match Attachment::new(&file_name, content_type.as_deref().unwrap_or(DEFAULT_CONTENT_TYPE), content) {
        Ok(mut attachment) => {
            attachment.is_inline = request.content_id.is_some();
            attachment.content_id = request.content_id;
            Some(attachment)
        }
        Err(_) => {
            errors.add(at("content_type"), "Not a valid media type (for example application/pdf).");
            None
        }
    }
}

pub fn is_content_id(text: &str) -> bool {
    !text.is_empty()
        && !is_longer_than(text, MAX_CONTENT_ID_CHARS)
        && !text.contains(['<', '>', ' ', '\t', '\r', '\n', '\0'])
}

pub fn required_mailbox(
    text: Option<&str>,
    field: impl Into<Cow<'static, str>>,
    errors: &mut FieldErrors,
) -> Option<Mailbox> {
    if is_blank(text) {
        errors.add(field, "A valid email address is required.");
        return None;
    }

    optional_mailbox(text, field, errors)
}

fn optional_mailbox(
    text: Option<&str>,
    field: impl Into<Cow<'static, str>>,
    errors: &mut FieldErrors,
) -> Option<Mailbox> {
    let text = text.filter(|text| !is_blank(Some(text)))?;
    let mailbox = if is_longer_than(text, MAX_LINE_CHARS) { None } else { Mailbox::parse(text) };
    if mailbox.is_none() {
        errors.add(field, INVALID_ADDRESS);
    }

    mailbox
}

fn required_mailboxes(texts: Option<&[String]>, field: &'static str, errors: &mut FieldErrors) -> Vec<Mailbox> {
    let texts = texts.unwrap_or_default();
    if texts.is_empty() {
        errors.add(field, "At least one recipient is required.");
    }

    mailboxes(texts, field, errors)
}

fn mailboxes(texts: &[String], field: &'static str, errors: &mut FieldErrors) -> Vec<Mailbox> {
    let numbered = texts.iter().enumerate();
    numbered.filter_map(|(index, text)| required_mailbox(Some(text), format!("{field}[{index}]"), errors)).collect()
}

pub fn without_empty(text: Option<String>) -> Option<String> {
    text.filter(|text| !text.is_empty())
}

fn printable(name: &str) -> String {
    name.chars().take(MAX_SHOWN_NAME_CHARS).map(|c| if c.is_control() { '?' } else { c }).collect()
}
