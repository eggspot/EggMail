use crate::anomalies::MimeAnomalies;
use crate::header_list::find_body_offset;
use crate::header_names::{self, HeaderId};
use crate::limits::MimeLimits;
use crate::part::{MimeMessage, MimePart};
use crate::transfer_encoding::{
    ContentTransferEncoding, append_base64, append_quoted_printable, choose_for_text,
};

const MAX_LINE_LENGTH: usize = 998;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EightBitDowngrade {
    NotNeeded,
    Downgraded(Vec<u8>),
    Impossible(String),
}

pub fn downgrade_eight_bit(message: &[u8], limits: &MimeLimits) -> EightBitDowngrade {
    if message[find_body_offset(message)..].is_ascii() {
        return EightBitDowngrade::NotNeeded;
    }

    let parsed = MimeMessage::parse_with(message, limits);
    let mut output = Vec::with_capacity(message.len() + message.len() / 2);
    match emit_part(parsed.root(), Role::Root, &mut output) {
        Ok(()) => EightBitDowngrade::Downgraded(output),
        Err(reason) => EightBitDowngrade::Impossible(reason),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Role {
    Root,
    EmbeddedRoot,
    BodyPart,
}

impl Role {
    fn is_message(self) -> bool {
        self != Self::BodyPart
    }
}

fn describe(part: &MimePart<'_>) -> String {
    if part.depth() == 0 {
        "the message".to_owned()
    } else {
        format!("a nested {} part", printable(&part.content_type().mime_type()))
    }
}

fn printable(value: &str) -> String {
    const MAX_SHOWN: usize = 64;
    let could_mislead = |c: char| {
        c.is_control()
            || matches!(
                c,
                '\u{61C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            )
    };
    let mut chars = value.chars();
    let mut shown: String =
        chars.by_ref().take(MAX_SHOWN).map(|c| if could_mislead(c) { '?' } else { c }).collect();
    if chars.next().is_some() {
        shown.push_str("...");
    }

    shown
}

fn emit_part(part: &MimePart<'_>, role: Role, output: &mut Vec<u8>) -> Result<(), String> {
    let raw = part.raw();
    if role != Role::Root && raw.is_ascii() {
        output.extend_from_slice(raw);
        return Ok(());
    }

    let headers = part.headers();
    if headers.anomalies().has_any(MimeAnomalies::TOO_MANY_HEADERS | MimeAnomalies::HEADER_BLOCK_TOO_LARGE) {
        return Err(format!("the header block of {} is too large to be rewritten", describe(part)));
    }

    if role != Role::Root && !raw[..headers.body_offset()].is_ascii() {
        return Err(format!(
            "the header fields of {} contain 8-bit characters and cannot be converted to 7-bit",
            describe(part)
        ));
    }

    if (part.is_multipart() && !part.children().is_empty()) || contains_plain_message(part) {
        emit_composite(part, role, output)
    } else {
        emit_leaf(part, role, output)
    }
}

fn contains_plain_message(part: &MimePart<'_>) -> bool {
    part.is_embedded_message() && part.content_type().subtype() == "rfc822"
}

fn emit_composite(part: &MimePart<'_>, role: Role, output: &mut Vec<u8>) -> Result<(), String> {
    let raw = part.raw();
    let holds_message = contains_plain_message(part);
    if holds_message
        && let Some(message) = part.children().first()
        && !message.raw()[..message.headers().body_offset()].is_ascii()
    {
        return Err(format!(
            "the embedded message in {} has 8-bit characters in its header fields and cannot be converted to 7-bit",
            describe(part)
        ));
    }

    let encoding = matches!(part.transfer_encoding(), ContentTransferEncoding::EightBit | ContentTransferEncoding::Binary)
        .then_some(ContentTransferEncoding::SevenBit);
    write_headers(part, encoding, role, false, output);
    let mut cursor = part.headers().body_offset();
    let child_role = if holds_message { Role::EmbeddedRoot } else { Role::BodyPart };
    for child in part.children() {
        copy_ascii(&raw[cursor..child.offset() - part.offset()], part, output)?;
        emit_part(child, child_role, output)?;
        cursor = child.end() - part.offset();
    }

    copy_ascii(&raw[cursor..], part, output)
}

fn copy_ascii(gap: &[u8], owner: &MimePart<'_>, output: &mut Vec<u8>) -> Result<(), String> {
    if !gap.is_ascii() {
        return Err(format!(
            "8-bit characters outside the body parts of {} (preamble, epilogue or delimiter lines) cannot be \
             converted to 7-bit",
            describe(owner)
        ));
    }

    output.extend_from_slice(gap);
    Ok(())
}

fn emit_leaf(part: &MimePart<'_>, role: Role, output: &mut Vec<u8>) -> Result<(), String> {
    let body = part.body();
    let encoding = leaf_encoding(part)?;
    let describe_as_utf8 =
        role.is_message() && !part.headers().contains(HeaderId::ContentType) && std::str::from_utf8(body).is_ok();
    write_headers(part, Some(encoding), role, describe_as_utf8, output);
    if encoding == ContentTransferEncoding::QuotedPrintable {
        append_quoted_printable(output, body);
    } else {
        append_base64(output, body);
        if role == Role::Root {
            output.extend_from_slice(b"\r\n");
        }
    }

    Ok(())
}

fn leaf_encoding(part: &MimePart<'_>) -> Result<ContentTransferEncoding, String> {
    let content_type = part.content_type();
    if content_type.is_multipart() {
        return Err(format!(
            "the multipart structure of {} could not be parsed, so its 8-bit content cannot be converted to 7-bit",
            describe(part)
        ));
    }

    if content_type.is_message() && !content_type.is_global_message() {
        return Err(format!(
            "{} is 8-bit and a message/{} entity cannot be re-encoded",
            describe(part),
            printable(content_type.subtype())
        ));
    }

    let is_textual = content_type.is_text() || content_type.is_message();
    match part.transfer_encoding() {
        ContentTransferEncoding::SevenBit | ContentTransferEncoding::EightBit if is_textual => {
            Ok(choose_for_text(part.body(), false, MAX_LINE_LENGTH))
        }
        encoding if encoding.is_identity() => Ok(ContentTransferEncoding::Base64),
        _ => Err(format!("{} declares a transfer encoding of its own but contains 8-bit bytes", describe(part))),
    }
}

fn write_headers(
    part: &MimePart<'_>,
    new_encoding: Option<ContentTransferEncoding>,
    role: Role,
    describe_as_utf8: bool,
    output: &mut Vec<u8>,
) {
    let data = part.raw();
    let headers = part.headers();
    let mut pending_encoding = new_encoding;
    for header in headers {
        if new_encoding.is_some() && header.id() == HeaderId::ContentTransferEncoding {
            if let Some(encoding) = pending_encoding.take() {
                write_field(output, header_names::CONTENT_TRANSFER_ENCODING, encoding.token());
            }
        } else {
            output.extend_from_slice(&data[header.offset()..header.end()]);
        }
    }

    if role.is_message() && !headers.contains(HeaderId::MimeVersion) {
        write_field(output, header_names::MIME_VERSION, "1.0");
    }

    if describe_as_utf8 {
        write_field(output, header_names::CONTENT_TYPE, "text/plain; charset=utf-8");
    }

    if let Some(encoding) = pending_encoding {
        write_field(output, header_names::CONTENT_TRANSFER_ENCODING, encoding.token());
    }

    output.extend_from_slice(&data[headers.header_block().len()..headers.body_offset()]);
}

fn write_field(output: &mut Vec<u8>, name: &str, value: &str) {
    for piece in [name, ": ", value, "\r\n"] {
        output.extend_from_slice(piece.as_bytes());
    }
}
