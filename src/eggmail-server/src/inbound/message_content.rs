use std::borrow::Cow;

use eggmail_mime::{AttachmentInfo, ExtractedContent, MimeHeader, MimeMessage, encoded_words};

pub const MAX_HEADERS: usize = 200;
pub const MAX_HEADER_VALUE_CHARS: usize = 8 * 1024;
const MAX_ENCODED_HEADER_BYTES: usize = 4 * MAX_HEADER_VALUE_CHARS;
const MAX_HEADER_NAME_CHARS: usize = 200;
const MAX_FILE_NAME_CHARS: usize = 255;
const MAX_DOWNLOAD_NAME_CHARS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadableHeader {
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadableMessage<'a> {
    pub headers: Vec<ReadableHeader>,
    pub text: Option<Cow<'a, str>>,
    pub html: Option<Cow<'a, str>>,
    pub is_truncated: bool,
    pub attachments: Vec<AttachmentInfo>,
}

impl ReadableHeader {
    fn of(header: &MimeHeader<'_>) -> Self {
        let value = header.value_up_to(MAX_ENCODED_HEADER_BYTES);
        Self {
            name: readable(&header.name(), MAX_HEADER_NAME_CHARS),
            value: readable(&encoded_words::decode(&value), MAX_HEADER_VALUE_CHARS),
        }
    }
}

impl<'a> ReadableMessage<'a> {
    pub fn of(message: &MimeMessage<'a>, max_body_bytes: usize) -> Self {
        let content = ExtractedContent::extract(message, max_body_bytes);
        Self {
            headers: message.headers().iter().take(MAX_HEADERS).map(ReadableHeader::of).collect(),
            is_truncated: content.text_truncated || content.html_truncated,
            text: content.text_body,
            html: content.html_body,
            attachments: content.attachments.into_iter().map(with_readable_name).collect(),
        }
    }

    pub fn first_value(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|header| header.name.eq_ignore_ascii_case(name)).map(|header| header.value.as_str())
    }
}

fn with_readable_name(attachment: AttachmentInfo) -> AttachmentInfo {
    AttachmentInfo { file_name: attachment.file_name.map(|name| readable(&name, MAX_FILE_NAME_CHARS)), ..attachment }
}

pub fn readable(text: &str, max_chars: usize) -> String {
    let mut cleaned = String::with_capacity(text.len().min(max_chars));
    let mut is_after_control = false;
    for character in text.chars().filter(|character| !is_invisible(*character)).take(max_chars) {
        if !character.is_control() {
            cleaned.push(character);
        } else if !is_after_control {
            cleaned.push(' ');
        }

        is_after_control = character.is_control();
    }

    cleaned.trim().to_owned()
}

pub fn is_invisible(character: char) -> bool {
    matches!(
        character,
        '\u{61c}'
            | '\u{180e}'
            | '\u{200b}'
            | '\u{200e}'..='\u{200f}'
            | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}'
            | '\u{feff}'
            | '\u{fff9}'..='\u{fffb}'
            | '\u{1bca0}'..='\u{1bca3}'
            | '\u{1d173}'..='\u{1d17a}'
            | '\u{e0000}'..='\u{e007f}'
    )
}

pub fn download_name(file_name: Option<&str>, fallback: &str) -> String {
    let leaf = file_name.unwrap_or_default().rsplit(['/', '\\']).next().unwrap_or_default();
    let is_safe = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '(' | ')' | ' ');
    let safe: String =
        leaf.chars().take(MAX_DOWNLOAD_NAME_CHARS).map(|c| if is_safe(c) { c } else { '_' }).collect();
    let name = safe.trim().trim_start_matches('.');
    if name.is_empty() { fallback.to_owned() } else { name.to_owned() }
}
