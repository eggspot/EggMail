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

        for part in leaves(message.root()) {
            content.add(part, max_body_bytes);
        }

        content
    }

    pub fn is_truncated(&self) -> bool {
        self.text_truncated || self.html_truncated || self.subject_truncated
    }

    fn add(&mut self, part: &MimePart<'a>, max_body_bytes: usize) {
        let content_type = part.content_type();
        let disposition = part.disposition();
        let marked_attachment = disposition.as_ref().is_some_and(ContentDisposition::is_attachment);
        let shown_as = if marked_attachment || !content_type.is_text() { "" } else { content_type.subtype() };
        match shown_as {
            "plain" if self.text_body.is_none() => {
                let (text, truncated) = self.read_text(part, max_body_bytes);
                self.text_body = Some(text);
                self.text_truncated = truncated;
            }
            "html" if self.html_body.is_none() => {
                let (html, truncated) = self.read_text(part, max_body_bytes);
                self.html_body = Some(html);
                self.html_truncated = truncated;
            }
            _ => {
                let content_id = part.content_id();
                let marked_inline = disposition.as_ref().is_some_and(ContentDisposition::is_inline);
                self.attachments.push(AttachmentInfo {
                    file_name: part.file_name_given(disposition.as_ref()).map(|name| single_line(&name).text),
                    content_type: content_type.mime_type(),
                    size: part.decoded_length(),
                    is_inline: marked_inline || (content_id.is_some() && !marked_attachment),
                    content_id,
                });
            }
        }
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
