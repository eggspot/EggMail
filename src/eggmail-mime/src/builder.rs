use std::borrow::Cow;
use std::sync::Arc;

use eggmail_core::email_address::is_valid_host_name;
use eggmail_core::{Clock, SystemClock, ids};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::addresses::Mailbox;
use crate::anomalies::MimeAnomalies;
use crate::content_type::ContentType;
use crate::date;
use crate::encoded_words::{self, LongWords};
use crate::error::MimeError;
use crate::folding::{MAX_LINE_LENGTH, append_field, validate_name, validate_value};
use crate::header_names;
use crate::line_endings::{BareCr, to_crlf};
use crate::parameters::append_parameter;
use crate::transfer_encoding::{ContentTransferEncoding, append_base64, append_quoted_printable, choose_for_text};

const MAX_ID_LENGTH: usize = 255;
const OPAQUE_FILE: &str = "application/octet-stream";

const DENIED_BY_DEFAULT: [&str; 27] = [
    "From",
    "Sender",
    "To",
    "Cc",
    "Bcc",
    "Reply-To",
    "Subject",
    "Date",
    "Message-ID",
    "MIME-Version",
    "Content-Type",
    "Content-Transfer-Encoding",
    "Content-Disposition",
    "Content-ID",
    "Content-Description",
    "Content-Length",
    "Return-Path",
    "Received",
    "DKIM-Signature",
    "Authentication-Results",
    "ARC-Seal",
    "ARC-Message-Signature",
    "ARC-Authentication-Results",
    "Resent-*",
    "In-Reply-To",
    "References",
    "X-Mta-*",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderPolicy {
    pub allowed: Vec<String>,
    pub denied: Vec<String>,
}

impl Default for HeaderPolicy {
    fn default() -> Self {
        Self { allowed: Vec::new(), denied: DENIED_BY_DEFAULT.map(str::to_owned).to_vec() }
    }
}

impl HeaderPolicy {
    pub fn allow_all() -> Self {
        Self { allowed: Vec::new(), denied: Vec::new() }
    }

    pub fn is_allowed(&self, name: &str) -> bool {
        let matches_any = |patterns: &[String]| patterns.iter().any(|pattern| matches_name(pattern, name));
        !matches_any(&self.denied) && (self.allowed.is_empty() || matches_any(&self.allowed))
    }
}

fn matches_name(pattern: &str, name: &str) -> bool {
    match pattern.strip_suffix('*') {
        Some(prefix) => name.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix)),
        None => pattern.eq_ignore_ascii_case(name),
    }
}

#[derive(Clone)]
pub struct MessageBuilderOptions {
    pub message_id_domain: String,
    pub clock: Arc<dyn Clock>,
    pub header_policy: HeaderPolicy,
    pub allow_utf8_headers: bool,
    pub allow_eight_bit_body: bool,
}

impl Default for MessageBuilderOptions {
    fn default() -> Self {
        Self {
            message_id_domain: "localhost".to_owned(),
            clock: Arc::new(SystemClock),
            header_policy: HeaderPolicy::default(),
            allow_utf8_headers: false,
            allow_eight_bit_body: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    file_name: String,
    content_type: ContentType,
    content: Vec<u8>,
    pub content_id: Option<String>,
    pub is_inline: bool,
}

impl Attachment {
    pub fn new(file_name: &str, content_type: &str, content: Vec<u8>) -> Result<Self, MimeError> {
        validate_value("filename", file_name, true)?;
        validate_value(header_names::CONTENT_TYPE, content_type, false)?;
        let base_name = file_name.rsplit(['/', '\\']).next().filter(|name| !name.is_empty());
        let parsed = ContentType::parse(content_type);
        if parsed.anomalies().has_any(MimeAnomalies::INVALID_CONTENT_TYPE) || parsed.is_multipart() {
            return Err(MimeError::cannot_build(format!(
                "Attachment content type must be a valid, non-multipart type/subtype: {content_type}"
            )));
        }

        Ok(Self {
            file_name: base_name.unwrap_or("attachment").to_owned(),
            content_type: parsed,
            content,
            content_id: None,
            is_inline: false,
        })
    }

    pub fn file_name(&self) -> &str {
        &self.file_name
    }

    pub fn content_type(&self) -> &ContentType {
        &self.content_type
    }

    pub fn content(&self) -> &[u8] {
        &self.content
    }

    fn must_stay_unencoded(&self) -> bool {
        self.content_type.is_message() && !self.content_type.is_global_message()
    }

    fn seven_bit_message(&self) -> Option<Cow<'_, [u8]>> {
        let content = self.must_stay_unencoded().then(|| to_crlf(&self.content, BareCr::ConvertToCrlf))?;
        let encoding = choose_for_text(&content, false, MAX_LINE_LENGTH);
        (encoding == ContentTransferEncoding::SevenBit).then_some(content)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltMessage {
    pub content: Vec<u8>,
    pub message_id: String,
    pub date: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CalendarBody {
    pub method: String,
    pub content: String,
}

#[derive(Default)]
pub struct MessageBuilder {
    options: MessageBuilderOptions,
    custom_headers: Vec<(String, String)>,
    pub from: Option<Mailbox>,
    pub sender: Option<Mailbox>,
    pub to: Vec<Mailbox>,
    pub cc: Vec<Mailbox>,
    pub bcc: Vec<Mailbox>,
    pub reply_to: Vec<Mailbox>,
    pub include_bcc_header: bool,
    pub subject: Option<String>,
    pub text_body: Option<String>,
    pub html_body: Option<String>,
    pub calendar: Option<CalendarBody>,
    pub message_id: Option<String>,
    pub date: Option<OffsetDateTime>,
    pub in_reply_to: Option<String>,
    pub references: Vec<String>,
    pub attachments: Vec<Attachment>,
}

enum Node<'a> {
    Text { subtype: Cow<'static, str>, text: &'a str },
    Binary { attachment: &'a Attachment, content_id: Option<String> },
    Multipart { subtype: &'static str, children: Vec<Node<'a>> },
}

pub fn generate_message_id(domain: &str, clock: &dyn Clock) -> Result<String, MimeError> {
    if !is_valid_host_name(domain) {
        return Err(MimeError::cannot_build(format!("Invalid Message-ID domain: {domain}")));
    }

    Ok(format!("<{}@{domain}>", ids::compact(ids::new_id_at(clock.now()))))
}

impl MessageBuilder {
    pub fn new(options: MessageBuilderOptions) -> Self {
        Self { options, ..Self::default() }
    }

    pub fn custom_headers(&self) -> &[(String, String)] {
        &self.custom_headers
    }

    pub fn add_header(&mut self, name: &str, value: &str) -> Result<(), MimeError> {
        validate_name(name)?;
        validate_value(name, value, true)?;
        if !self.options.header_policy.is_allowed(name) {
            return Err(MimeError::cannot_build(format!("Header '{name}' is not allowed by the header policy.")));
        }

        self.custom_headers.push((name.to_owned(), value.to_owned()));
        Ok(())
    }

    pub fn build(&self) -> Result<BuiltMessage, MimeError> {
        let date = self.date.unwrap_or_else(|| self.options.clock.now());
        let message_id = match &self.message_id {
            Some(id) => bracketed_id(header_names::MESSAGE_ID, id)?,
            None => generate_message_id(&self.options.message_id_domain, self.options.clock.as_ref())?,
        };
        let root = self.structure()?;
        let mut content = self.header_fields(date, &message_id)?.into_bytes();
        self.write_node(&mut content, &root)?;
        if !content.ends_with(b"\r\n") {
            content.extend_from_slice(b"\r\n");
        }

        Ok(BuiltMessage { content, message_id, date })
    }

    fn header_fields(&self, date: OffsetDateTime, message_id: &str) -> Result<String, MimeError> {
        let utf8 = self.options.allow_utf8_headers;
        let from = self.from.as_ref().ok_or_else(|| MimeError::cannot_build("A message needs a From mailbox."))?;
        let mut fields = String::with_capacity(512);
        append_field(&mut fields, header_names::DATE, &date::format(date), false)?;
        append_mailboxes(&mut fields, header_names::FROM, std::slice::from_ref(from), utf8)?;
        append_mailboxes(&mut fields, header_names::SENDER, self.sender.as_slice(), utf8)?;
        append_mailboxes(&mut fields, header_names::REPLY_TO, &self.reply_to, utf8)?;
        append_mailboxes(&mut fields, header_names::TO, &self.to, utf8)?;
        append_mailboxes(&mut fields, header_names::CC, &self.cc, utf8)?;
        if self.include_bcc_header {
            append_mailboxes(&mut fields, header_names::BCC, &self.bcc, utf8)?;
        }

        if let Some(subject) = &self.subject {
            validate_value(header_names::SUBJECT, subject, true)?;
            let keep_as_utf8 = utf8 && !subject.contains("=?");
            let value = if keep_as_utf8 { subject.into() } else { encoded_words::encode(subject, LongWords::Encode) };
            append_field(&mut fields, header_names::SUBJECT, &value, utf8)?;
        }

        append_field(&mut fields, header_names::MESSAGE_ID, message_id, false)?;
        if let Some(id) = &self.in_reply_to {
            let id = bracketed_id(header_names::MESSAGE_ID, id)?;
            append_field(&mut fields, header_names::IN_REPLY_TO, &id, false)?;
        }

        if !self.references.is_empty() {
            let ids = self.references.iter().map(|id| bracketed_id(header_names::MESSAGE_ID, id));
            let ids = ids.collect::<Result<Vec<_>, _>>()?.join(" ");
            append_field(&mut fields, header_names::REFERENCES, &ids, false)?;
        }

        for (name, value) in &self.custom_headers {
            let value = if utf8 { value.into() } else { encoded_words::encode(value, LongWords::Keep) };
            append_field(&mut fields, name, &value, utf8)?;
        }

        append_field(&mut fields, header_names::MIME_VERSION, "1.0", false)?;
        Ok(fields)
    }

    fn structure(&self) -> Result<Node<'_>, MimeError> {
        let mut inlines = Vec::new();
        let mut regular = Vec::new();
        for attachment in &self.attachments {
            let content_id = match &attachment.content_id {
                Some(id) => Some(bare_id(header_names::CONTENT_ID, id)?),
                None => None,
            };
            if attachment.is_inline && self.html_body.is_some() {
                let content_id = match content_id {
                    Some(id) => id,
                    None => bare_id(header_names::CONTENT_ID, &self.generate_content_id())?,
                };
                inlines.push(Node::Binary { attachment, content_id: Some(content_id) });
            } else {
                regular.push(Node::Binary { attachment, content_id });
            }
        }

        let html = self.html_body.as_deref().map(|text| Node::Text { subtype: "html".into(), text });
        let html = html.map(|html| {
            if inlines.is_empty() {
                return html;
            }

            let mut children = vec![html];
            children.append(&mut inlines);
            Node::Multipart { subtype: "related", children }
        });
        let text = self.text_body.as_deref().map(|text| Node::Text { subtype: "plain".into(), text });
        let calendar = self.calendar.as_ref().map(calendar_node).transpose()?;
        let mut alternatives: Vec<Node<'_>> = [text, html, calendar].into_iter().flatten().collect();
        let body = if alternatives.len() > 1 {
            Some(Node::Multipart { subtype: "alternative", children: alternatives })
        } else {
            alternatives.pop()
        };
        if regular.is_empty() {
            return Ok(body.unwrap_or(Node::Text { subtype: "plain".into(), text: "" }));
        }

        let children = body.into_iter().chain(regular).collect();
        Ok(Node::Multipart { subtype: "mixed", children })
    }

    fn generate_content_id(&self) -> String {
        let id = ids::compact(ids::new_id_at(self.options.clock.now()));
        format!("{id}@{}", self.options.message_id_domain)
    }

    fn write_node(&self, output: &mut Vec<u8>, node: &Node<'_>) -> Result<(), MimeError> {
        match node {
            Node::Text { subtype, text } => self.write_text(output, subtype, text),
            Node::Binary { attachment, content_id } => write_attachment(output, attachment, content_id.as_deref()),
            Node::Multipart { subtype, children } => self.write_multipart(output, subtype, children),
        }
    }

    fn write_text(&self, output: &mut Vec<u8>, subtype: &str, text: &str) -> Result<(), MimeError> {
        let bytes = to_crlf(text.as_bytes(), BareCr::ConvertToCrlf);
        let encoding = choose_for_text(&bytes, self.options.allow_eight_bit_body, MAX_LINE_LENGTH);
        let is_plain_ascii = encoding == ContentTransferEncoding::SevenBit;
        let charset = if is_plain_ascii { "us-ascii" } else { "utf-8" };
        let mut fields = String::new();
        let content_type = format!("text/{subtype}; charset={charset}");
        append_field(&mut fields, header_names::CONTENT_TYPE, &content_type, false)?;
        append_field(&mut fields, header_names::CONTENT_TRANSFER_ENCODING, encoding.token(), false)?;
        fields.push_str("\r\n");
        output.extend_from_slice(fields.as_bytes());
        match encoding {
            ContentTransferEncoding::QuotedPrintable => append_quoted_printable(output, &bytes),
            ContentTransferEncoding::Base64 => append_base64(output, &bytes),
            _ => output.extend_from_slice(&bytes),
        }

        Ok(())
    }

    fn write_multipart(&self, output: &mut Vec<u8>, subtype: &str, children: &[Node<'_>]) -> Result<(), MimeError> {
        let boundary = format!("=_EggMail_{}", Uuid::new_v4().simple());
        let mut content_type = format!("multipart/{subtype}");
        append_parameter(&mut content_type, "boundary", &boundary);
        let mut fields = String::new();
        append_field(&mut fields, header_names::CONTENT_TYPE, &content_type, false)?;
        output.extend_from_slice(fields.as_bytes());
        for child in children {
            output.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
            self.write_node(output, child)?;
        }

        output.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        Ok(())
    }
}

fn calendar_node(calendar: &CalendarBody) -> Result<Node<'_>, MimeError> {
    let is_word = !calendar.method.is_empty() && calendar.method.bytes().all(|byte| byte.is_ascii_alphabetic());
    if !is_word {
        return Err(MimeError::cannot_build("The method of an invitation must be a single word."));
    }

    Ok(Node::Text { subtype: format!("calendar; method={}", calendar.method).into(), text: &calendar.content })
}

fn write_attachment(output: &mut Vec<u8>, attachment: &Attachment, content_id: Option<&str>) -> Result<(), MimeError> {
    let message = attachment.seven_bit_message();
    let is_opaque_message = message.is_none() && attachment.must_stay_unencoded();
    let mut content_type = if is_opaque_message { OPAQUE_FILE.to_owned() } else { attachment.content_type.mime_type() };
    let encoding = if message.is_some() { ContentTransferEncoding::SevenBit } else { ContentTransferEncoding::Base64 };
    append_parameter(&mut content_type, "name", &attachment.file_name);
    let is_inline = attachment.is_inline && content_id.is_some();
    let mut disposition = if is_inline { "inline" } else { "attachment" }.to_owned();
    append_parameter(&mut disposition, "filename", &attachment.file_name);
    let mut fields = String::new();
    append_field(&mut fields, header_names::CONTENT_TYPE, &content_type, false)?;
    append_field(&mut fields, header_names::CONTENT_TRANSFER_ENCODING, encoding.token(), false)?;
    append_field(&mut fields, header_names::CONTENT_DISPOSITION, &disposition, false)?;
    if let Some(id) = content_id {
        append_field(&mut fields, header_names::CONTENT_ID, &format!("<{id}>"), false)?;
    }

    fields.push_str("\r\n");
    output.extend_from_slice(fields.as_bytes());
    match message {
        Some(message) => output.extend_from_slice(&message),
        None => append_base64(output, &attachment.content),
    }

    Ok(())
}

fn append_mailboxes(fields: &mut String, name: &str, mailboxes: &[Mailbox], allow_utf8: bool) -> Result<(), MimeError> {
    if mailboxes.is_empty() {
        return Ok(());
    }

    let values = mailboxes.iter().map(|mailbox| mailbox.to_header_value(allow_utf8));
    let value = values.collect::<Result<Vec<_>, _>>()?.join(", ");
    append_field(fields, name, &value, allow_utf8)
}

pub fn is_message_id(id: &str) -> bool {
    bare_id(header_names::MESSAGE_ID, id).is_ok()
}

fn bracketed_id(header: &str, id: &str) -> Result<String, MimeError> {
    bare_id(header, id).map(|id| format!("<{id}>"))
}

fn bare_id(header: &str, id: &str) -> Result<String, MimeError> {
    let id = id.trim();
    let id = id.strip_prefix('<').and_then(|rest| rest.strip_suffix('>')).unwrap_or(id);
    if id.is_empty() || id.len() > MAX_ID_LENGTH {
        return Err(MimeError::cannot_build(format!("{header} must be 1 to {MAX_ID_LENGTH} characters.")));
    }

    validate_value(header, id, false)?;
    match id.chars().find(|c| " \t<>()\"\\,;:".contains(*c)) {
        Some(c) => Err(MimeError::cannot_build(format!("{header} contains a character that is not allowed: '{c}'."))),
        None => Ok(id.to_owned()),
    }
}
