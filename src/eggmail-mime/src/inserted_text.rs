use std::borrow::Cow;

use crate::content::MessageParts;
use crate::header_names;
use crate::part::{MimeMessage, MimePart};
use crate::transfer_encoding::append_quoted_printable;
use crate::{ContentDisposition, MessageHeaderEditor};

const LONGEST_BODY: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertAt {
    Top,
    Bottom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsertedText<'t> {
    pub at: InsertAt,
    pub text: &'t str,
    pub html: &'t str,
}

pub fn insert_text(raw: &[u8], inserted: &[InsertedText<'_>]) -> Option<Vec<u8>> {
    let message = MimeMessage::parse(raw);
    if inserted.is_empty() || is_sealed(&message) {
        return None;
    }

    let parts = MessageParts::of(&message);
    let mut replaced: Vec<(&MimePart<'_>, Vec<u8>)> = Vec::new();
    for (part, is_html) in [(parts.text, false), (parts.html, true)] {
        if let Some(part) = part.filter(|part| !is_named_file(part)) {
            replaced.push((part, rewritten(part, inserted, is_html)?));
        }
    }

    if replaced.is_empty() {
        return None;
    }

    replaced.sort_by_key(|(part, _)| part.offset());
    let mut result = Vec::with_capacity(raw.len() + replaced.iter().map(|(_, part)| part.len()).sum::<usize>());
    let mut copied = 0;
    for (part, new) in replaced {
        result.extend_from_slice(raw.get(copied..part.offset())?);
        result.extend_from_slice(&new);
        copied = part.end();
    }

    result.extend_from_slice(raw.get(copied..)?);
    Some(result)
}

fn is_sealed(message: &MimeMessage<'_>) -> bool {
    message.parts().any(|part| {
        let content_type = part.content_type();
        content_type.matches("multipart", "signed")
            || content_type.matches("multipart", "encrypted")
            || content_type.matches("application", "pkcs7-mime")
            || content_type.matches("application", "x-pkcs7-mime")
    })
}

fn is_named_file(part: &MimePart<'_>) -> bool {
    part.disposition().as_ref().is_some_and(ContentDisposition::is_attachment)
}

fn rewritten(part: &MimePart<'_>, inserted: &[InsertedText<'_>], is_html: bool) -> Option<Vec<u8>> {
    let decoded = part.text(LONGEST_BODY);
    if decoded.truncated {
        return None;
    }

    let mut text = decoded.text.replace("\r\n", "\n");
    for each in inserted {
        text = if is_html { with_html(&text, each) } else { with_text(&text, each) };
    }

    let subtype = part.content_type().subtype();
    let mut parameters = String::new();
    for parameter in part.content_type().parameters().iter().filter(|parameter| parameter.name != "charset") {
        crate::parameters::append_parameter(&mut parameters, &parameter.name, &parameter.value);
    }

    let mut editor = MessageHeaderEditor::new(part.raw());
    let content_type = format!("text/{subtype}; charset=utf-8{parameters}");
    editor.replace(header_names::CONTENT_TYPE, &content_type, false).ok()?;
    editor.replace(header_names::CONTENT_TRANSFER_ENCODING, "quoted-printable", false).ok()?;
    let edited = editor.to_bytes();
    let body_length = part.body().len();
    let mut result = edited.get(..edited.len().checked_sub(body_length)?)?.to_vec();
    append_quoted_printable(&mut result, text.replace('\n', "\r\n").as_bytes());
    Some(result)
}

fn with_text(text: &str, inserted: &InsertedText<'_>) -> String {
    let added = inserted.text.trim_end();
    match inserted.at {
        InsertAt::Top => format!("{added}\n\n{text}"),
        InsertAt::Bottom => format!("{}\n\n{added}\n", text.trim_end()),
    }
}

fn with_html(html: &str, inserted: &InsertedText<'_>) -> String {
    let lower = html.to_ascii_lowercase();
    let position = match inserted.at {
        InsertAt::Top => after_opening(&lower, "<body").unwrap_or(0),
        InsertAt::Bottom => {
            lower.rfind("</body").or_else(|| lower.rfind("</html")).unwrap_or(html.len())
        }
    };
    let (before, after) = html.split_at(position);
    let added: Cow<'_, str> = inserted.html.into();
    format!("{before}{added}{after}")
}

fn after_opening(lower: &str, tag: &str) -> Option<usize> {
    let start = lower.find(tag)?;
    let end = lower[start..].find('>')?;
    Some(start + end + 1)
}
