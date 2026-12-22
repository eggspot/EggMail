use std::borrow::Cow;

use crate::anomalies::MimeAnomalies;
use crate::content_type::ContentDisposition;
use crate::encoded_words;
use crate::header_names::HeaderId;
use crate::part::{MimeMessage, MimePart};

pub const DEFAULT_MAX_STORED_BODY_BYTES: usize = 256 * 1024;
pub const MAX_SUBJECT_CHARS: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentInfo {
    pub file_name: Option<String>,
    pub content_type: String,
    pub size: usize,
    pub content_id: Option<String>,
    pub is_inline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ExtractedContent<'a> {
    pub subject: Option<String>,
    pub text_body: Option<Cow<'a, str>>,
    pub html_body: Option<Cow<'a, str>>,
    pub attachments: Vec<AttachmentInfo>,
    pub text_truncated: bool,
    pub html_truncated: bool,
    pub subject_truncated: bool,
    pub anomalies: MimeAnomalies,
}

#[derive(Debug, Default)]
pub struct MessageParts<'p, 'a> {
    pub text: Option<&'p MimePart<'a>>,
    pub html: Option<&'p MimePart<'a>>,
    pub attachments: Vec<&'p MimePart<'a>>,
}

impl<'p, 'a> MessageParts<'p, 'a> {
    pub fn of(message: &'p MimeMessage<'a>) -> Self {
        let mut parts = Self::default();
        for part in leaves(message.root()) {
            let is_body = part.content_type().is_text()
                && !part.disposition().as_ref().is_some_and(ContentDisposition::is_attachment);
            match part.content_type().subtype() {
                "plain" if is_body && parts.text.is_none() => parts.text = Some(part),
                "html" if is_body && parts.html.is_none() => parts.html = Some(part),
                _ => parts.attachments.push(part),
            }
        }

        parts
    }
}

impl AttachmentInfo {
    pub fn of(part: &MimePart<'_>) -> Self {
        let disposition = part.disposition();
        let content_id = part.content_id();
        let marked_attachment = disposition.as_ref().is_some_and(ContentDisposition::is_attachment);
        let marked_inline = disposition.as_ref().is_some_and(ContentDisposition::is_inline);
        Self {
            file_name: part.file_name_given(disposition.as_ref()).map(|name| single_line(&name).text),
            content_type: part.content_type().mime_type(),
            size: part.decoded_length(),
            is_inline: marked_inline || (content_id.is_some() && !marked_attachment),
            content_id,
        }
    }
}

impl<'a> ExtractedContent<'a> {
    pub fn extract(message: &MimeMessage<'a>, max_body_bytes: usize) -> Self {
        let mut content = Self { anomalies: message.anomalies(), ..Self::default() };
        if let Some(header) = message.headers().first(HeaderId::Subject) {
            let value = header.value_up_to(message.limits().max_header_value_bytes);
            let decoded = encoded_words::decode_noting(&value, &mut content.anomalies);
            let line = single_line(&decoded);
            content.subject = Some(line.text);
            content.subject_truncated = line.truncated;
        }

        let parts = MessageParts::of(message);
        if let Some(part) = parts.text {
            let (text, truncated) = content.read_text(part, max_body_bytes);
            content.text_body = Some(text);
            content.text_truncated = truncated;
        }

        if let Some(part) = parts.html {
            let (html, truncated) = content.read_text(part, max_body_bytes);
            content.html_body = Some(html);
            content.html_truncated = truncated;
        }

        content.attachments = parts.attachments.into_iter().map(AttachmentInfo::of).collect();
        content
    }

    pub fn is_truncated(&self) -> bool {
        self.text_truncated || self.html_truncated || self.subject_truncated
    }

    fn read_text(&mut self, part: &MimePart<'a>, max_body_bytes: usize) -> (Cow<'a, str>, bool) {
        let decoded = part.text(max_body_bytes);
        self.anomalies |= decoded.anomalies;
        let mut text = decoded.text;
        if text.contains('\0') {
            text.to_mut().retain(|c| c != '\0');
        }

        let fits = text.len() <= max_body_bytes;
        if !fits {
            let end = text.floor_char_boundary(max_body_bytes);
            text.to_mut().truncate(end);
        }

        (text, decoded.truncated || !fits)
    }
}

fn leaves<'p, 'a>(root: &'p MimePart<'a>) -> Vec<&'p MimePart<'a>> {
    let mut leaves = Vec::new();
    let mut stack = vec![root];
    while let Some(part) = stack.pop() {
        if part.is_multipart() {
            stack.extend(part.children().iter().rev());
        } else {
            leaves.push(part);
        }
    }

    leaves
}

struct SingleLine {
    text: String,
    truncated: bool,
}

fn single_line(value: &str) -> SingleLine {
    let mut chars = value.chars();
    let mut text = String::with_capacity(value.len().min(MAX_SUBJECT_CHARS));
    let mut after_control = false;
    for c in chars.by_ref().take(MAX_SUBJECT_CHARS) {
        if !c.is_control() {
            text.push(c);
        } else if !after_control {
            text.push(' ');
        }

        after_control = c.is_control();
    }

    SingleLine { text: text.trim().to_owned(), truncated: chars.next().is_some() }
}
