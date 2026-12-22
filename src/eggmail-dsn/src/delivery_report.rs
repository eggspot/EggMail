use std::error::Error;
use std::fmt::{self, Write as _};

use aws_lc_rs::rand;
use eggmail_core::{EmailAddress, hex};
use eggmail_mime::transfer_encoding::append_base64;
use eggmail_mime::{date, inspection};
use time::{OffsetDateTime, UtcOffset};

const DEFAULT_MAX_RETURNED_BYTES: usize = 64 * 1024;
const DEFAULT_FROM_LOCAL_PART: &str = "mailer-daemon";
const MAX_DIAGNOSTIC_LENGTH: usize = 900;
const TOKEN_LENGTH: usize = 12;
const LINE_ENDING: &str = "\r\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryAction {
    Failed,
    Delayed,
    Delivered,
    Relayed,
    Expanded,
}

impl DeliveryAction {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Delayed => "delayed",
            Self::Delivered => "delivered",
            Self::Relayed => "relayed",
            Self::Expanded => "expanded",
        }
    }

    fn subject(self) -> &'static str {
        match self {
            Self::Failed => "Undelivered Mail Returned to Sender",
            Self::Delayed => "Delayed Mail (still being retried)",
            Self::Delivered => "Successful Mail Delivery Report",
            Self::Relayed | Self::Expanded => "Mail Delivery Status Report",
        }
    }

    fn explanation(self) -> &'static str {
        match self {
            Self::Failed => {
                "I'm sorry to have to inform you that your message could not be delivered to one or more recipients. \
                 It was not accepted by the destination mail system, and no further delivery attempts will be made."
            }
            Self::Delayed => {
                "Your message has not been delivered yet. This is only a warning: delivery will keep being attempted \
                 and you do not need to resend it."
            }
            Self::Delivered => "Your message was delivered to the recipients listed below.",
            Self::Relayed | Self::Expanded => "This is a delivery status report for your message.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ReturnedContent {
    #[default]
    Headers,
    Full,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportedRecipient {
    pub address: EmailAddress,
    pub status: String,
    pub diagnostic: Option<String>,
    pub remote_mta: Option<String>,
    pub last_attempt: Option<OffsetDateTime>,
    pub will_retry_until: Option<OffsetDateTime>,
    pub original_recipient: Option<String>,
}

impl ReportedRecipient {
    pub fn new(address: EmailAddress, status: impl Into<String>) -> Self {
        Self {
            address,
            status: status.into(),
            diagnostic: None,
            remote_mta: None,
            last_attempt: None,
            will_retry_until: None,
            original_recipient: None,
        }
    }

    fn needs_utf8(&self) -> bool {
        let optional_texts = [&self.original_recipient, &self.diagnostic, &self.remote_mta];
        !self.address.as_str().is_ascii() || optional_texts.into_iter().flatten().any(|text| !text.is_ascii())
    }

    fn append_summary(&self, text: &mut String) {
        let _ = write!(text, "  <{}>: {}", printable(self.address.as_str()), printable(&self.status));
        if let Some(diagnostic) = &self.diagnostic {
            let _ = write!(text, " ({})", shortened_diagnostic(diagnostic));
        }

        text.push_str(LINE_ENDING);
    }

    fn append_status_fields(&self, action: DeliveryAction, text: &mut String) {
        if let Some(original_recipient) = &self.original_recipient {
            append_field(text, "Original-Recipient", &typed_address(original_recipient));
        }

        append_field(text, "Final-Recipient", &typed_address(self.address.as_str()));
        append_field(text, "Action", action.as_str());
        append_field(text, "Status", &printable(&self.status));
        if let Some(remote_mta) = &self.remote_mta {
            append_field(text, "Remote-MTA", &format!("dns; {}", printable(remote_mta)));
        }

        if let Some(diagnostic) = &self.diagnostic {
            append_field(text, "Diagnostic-Code", &format!("smtp; {}", shortened_diagnostic(diagnostic)));
        }

        if let Some(last_attempt) = self.last_attempt {
            append_field(text, "Last-Attempt-Date", &utc_date(last_attempt));
        }

        if let (DeliveryAction::Delayed, Some(will_retry_until)) = (action, self.will_retry_until) {
            append_field(text, "Will-Retry-Until", &utc_date(will_retry_until));
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeliveryReport<'a> {
    pub reporting_mta: String,
    pub to: EmailAddress,
    pub action: DeliveryAction,
    pub recipients: Vec<ReportedRecipient>,
    pub arrived_at: OffsetDateTime,
    pub reported_at: OffsetDateTime,
    pub original_message: &'a [u8],
    pub returned_content: ReturnedContent,
    pub max_returned_bytes: usize,
    pub original_envelope_id: Option<String>,
    pub from_local_part: String,
    pub token: Option<String>,
}

impl<'a> DeliveryReport<'a> {
    pub fn new(
        reporting_mta: impl Into<String>,
        to: EmailAddress,
        action: DeliveryAction,
        recipients: Vec<ReportedRecipient>,
        original_message: &'a [u8],
        arrived_at: OffsetDateTime,
        reported_at: OffsetDateTime,
    ) -> Self {
        Self {
            reporting_mta: reporting_mta.into(),
            to,
            action,
            recipients,
            arrived_at,
            reported_at,
            original_message,
            returned_content: ReturnedContent::default(),
            max_returned_bytes: DEFAULT_MAX_RETURNED_BYTES,
            original_envelope_id: None,
            from_local_part: DEFAULT_FROM_LOCAL_PART.to_owned(),
            token: None,
        }
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, MissingRecipients> {
        if self.recipients.is_empty() {
            return Err(MissingRecipients);
        }

        let token = self.token.clone().unwrap_or_else(random_token);
        let boundary = format!("=_dsn_{token}");
        let original_is_international = inspection::has_valid_utf8_headers(self.original_message);
        let returned = self.returned_bytes();
        let mut output = Vec::with_capacity(returned.len() + 4096);

        output.extend_from_slice(self.headers(&token, &boundary).as_bytes());
        output.extend_from_slice(b"This is a MIME-encapsulated message.\r\n\r\n");
        output.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        append_explanation(&mut output, &self.explanation());
        output.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        output.extend_from_slice(self.status_part(original_is_international).as_bytes());
        output.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
        let returned_type = self.returned_type(original_is_international);
        output.extend_from_slice(
            format!("Content-Type: {returned_type}\r\nContent-Transfer-Encoding: 8bit\r\n\r\n").as_bytes(),
        );
        output.extend_from_slice(returned);
        if !returned.ends_with(b"\n") {
            output.extend_from_slice(LINE_ENDING.as_bytes());
        }

        output.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
        Ok(output)
    }

    fn headers(&self, token: &str, boundary: &str) -> String {
        let host = printable(&self.reporting_mta);
        let mut headers = String::with_capacity(512);
        append_field(
            &mut headers,
            "From",
            &format!("Mail Delivery System <{}@{host}>", printable(&self.from_local_part)),
        );
        append_field(&mut headers, "To", &format!("<{}>", printable(self.to.as_str())));
        append_field(&mut headers, "Subject", self.action.subject());
        append_field(&mut headers, "Date", &utc_date(self.reported_at));
        append_field(&mut headers, "Message-ID", &format!("<dsn-{token}@{host}>"));
        append_field(&mut headers, "Auto-Submitted", "auto-replied");
        append_field(&mut headers, "MIME-Version", "1.0");
        append_field(
            &mut headers,
            "Content-Type",
            &format!("multipart/report; report-type=delivery-status;\r\n\tboundary=\"{boundary}\""),
        );
        headers.push_str(LINE_ENDING);
        headers
    }

    fn explanation(&self) -> String {
        let mut text = format!(
            "This is the mail system at host {}.\r\n\r\n{}\r\n\r\nRecipients:\r\n",
            printable(&self.reporting_mta),
            self.action.explanation()
        );
        for recipient in &self.recipients {
            recipient.append_summary(&mut text);
        }

        text
    }

    fn status_part(&self, original_is_international: bool) -> String {
        let mut part = String::with_capacity(1024);
        if original_is_international || self.needs_utf8() {
            append_field(&mut part, "Content-Type", "message/global-delivery-status");
            append_field(&mut part, "Content-Transfer-Encoding", "8bit");
        } else {
            append_field(&mut part, "Content-Type", "message/delivery-status");
        }

        part.push_str(LINE_ENDING);
        append_field(&mut part, "Reporting-MTA", &format!("dns; {}", printable(&self.reporting_mta)));
        if let Some(envelope_id) = &self.original_envelope_id {
            append_field(&mut part, "Original-Envelope-Id", &printable(envelope_id));
        }

        append_field(&mut part, "Arrival-Date", &utc_date(self.arrived_at));
        for recipient in &self.recipients {
            part.push_str(LINE_ENDING);
            recipient.append_status_fields(self.action, &mut part);
        }

        part
    }

    fn needs_utf8(&self) -> bool {
        !self.reporting_mta.is_ascii()
            || self.original_envelope_id.as_deref().is_some_and(|envelope_id| !envelope_id.is_ascii())
            || self.recipients.iter().any(ReportedRecipient::needs_utf8)
    }

    fn returned_type(&self, original_is_international: bool) -> &'static str {
        match (self.returned_content, original_is_international) {
            (ReturnedContent::Full, true) => "message/global",
            (ReturnedContent::Full, false) => "message/rfc822",
            (ReturnedContent::Headers, true) => "message/global-headers",
            (ReturnedContent::Headers, false) => "text/rfc822-headers",
        }
    }

    fn returned_bytes(&self) -> &'a [u8] {
        let original = self.original_message;
        let wanted = match self.returned_content {
            ReturnedContent::Full => original,
            ReturnedContent::Headers => header_lines(original),
        };
        cut_at_line_end(wanted, self.max_returned_bytes)
    }
}

fn append_field(text: &mut String, name: &str, value: &str) {
    let _ = write!(text, "{name}: {value}\r\n");
}

fn append_explanation(output: &mut Vec<u8>, text: &str) {
    output.extend_from_slice(b"Content-Type: text/plain; charset=utf-8\r\n");
    if text.is_ascii() {
        output.extend_from_slice(b"Content-Transfer-Encoding: 7bit\r\n\r\n");
        output.extend_from_slice(text.as_bytes());
    } else {
        output.extend_from_slice(b"Content-Transfer-Encoding: base64\r\n\r\n");
        append_base64(output, text.as_bytes());
        output.extend_from_slice(LINE_ENDING.as_bytes());
    }
}

fn random_token() -> String {
    let mut token = [0; TOKEN_LENGTH];
    rand::fill(&mut token).expect("the operating system provides random bytes");
    hex::encode(&token)
}

fn utc_date(value: OffsetDateTime) -> String {
    date::format(value.to_offset(UtcOffset::UTC))
}

fn typed_address(address: &str) -> String {
    let address = printable(address);
    let address_type = if address.is_ascii() { "rfc822" } else { "utf-8" };
    format!("{address_type}; {address}")
}

fn shortened_diagnostic(diagnostic: &str) -> String {
    let mut diagnostic = printable(diagnostic);
    diagnostic.truncate(diagnostic.floor_char_boundary(MAX_DIAGNOSTIC_LENGTH));
    diagnostic
}

fn printable(text: &str) -> String {
    let printable: String = text.chars().map(|c| if c.is_control() || is_bidi_control(c) { ' ' } else { c }).collect();
    printable.trim().to_owned()
}

fn is_bidi_control(character: char) -> bool {
    matches!(
        character,
        '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
    )
}

fn header_lines(message: &[u8]) -> &[u8] {
    match message.windows(4).position(|window| window == b"\r\n\r\n") {
        Some(position) => &message[..position + 2],
        None => message,
    }
}

fn cut_at_line_end(content: &[u8], max_length: usize) -> &[u8] {
    if content.len() <= max_length {
        return content;
    }

    match content[..max_length].iter().rposition(|byte| *byte == b'\n') {
        Some(position) => &content[..=position],
        None => &content[..character_start(content, max_length)],
    }
}

fn character_start(content: &[u8], position: usize) -> usize {
    const CONTINUATION_MASK: u8 = 0xC0;
    const CONTINUATION: u8 = 0x80;
    let is_start = |index: &usize| content[*index] & CONTINUATION_MASK != CONTINUATION;
    (0..=position).rev().find(is_start).unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MissingRecipients;

impl fmt::Display for MissingRecipients {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("A delivery report needs at least one recipient.")
    }
}

impl Error for MissingRecipients {}
