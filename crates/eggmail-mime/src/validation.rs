use crate::addresses::AddressList;
use crate::anomalies::MimeAnomalies;
use crate::date;
use crate::header_list::HeaderList;
use crate::header_names::{self, HeaderId};
use crate::inspection::{MessageInspection, inspect};
use crate::limits::MimeLimits;
use crate::part::MimeMessage;

const MAX_DATE_BYTES: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum IssueSeverity {
    Info,
    Warning,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MessageIssueCode {
    MissingFrom,
    DuplicateSingletonHeader,
    InvalidFrom,
    MultipleFromWithoutSender,
    MissingDate,
    InvalidDate,
    MissingMessageId,
    MalformedHeader,
    HeaderLineTooLong,
    BodyLineTooLong,
    BareLineFeed,
    BareCarriageReturn,
    NulInHeaders,
    NulInBody,
    TooManyHeaders,
    HeaderBlockTooLarge,
    NoHeaderBodySeparator,
    Utf8Headers,
    EightBitBody,
    TooManyReceivedHeaders,
    MimeStructure,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageIssue {
    pub code: MessageIssueCode,
    pub severity: IssueSeverity,
    pub message: String,
    pub header_name: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MessageValidationOptions {
    pub check_mime_structure: bool,
    pub max_received_headers: usize,
}

impl Default for MessageValidationOptions {
    fn default() -> Self {
        Self { check_mime_structure: true, max_received_headers: 100 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageValidation {
    pub issues: Vec<MessageIssue>,
    pub anomalies: MimeAnomalies,
    pub header_count: usize,
    pub received_count: usize,
    pub inspection: MessageInspection,
}

impl MessageValidation {
    pub fn worst_severity(&self) -> Option<IssueSeverity> {
        self.issues.iter().map(|issue| issue.severity).max()
    }

    pub fn has_errors(&self) -> bool {
        self.worst_severity() == Some(IssueSeverity::Error)
    }

    pub fn has(&self, code: MessageIssueCode) -> bool {
        self.issues.iter().any(|issue| issue.code == code)
    }

    fn add(&mut self, code: MessageIssueCode, severity: IssueSeverity, message: impl Into<String>) {
        self.issues.push(MessageIssue { code, severity, message: message.into(), header_name: None });
    }

    fn add_for(&mut self, name: &'static str, code: MessageIssueCode, severity: IssueSeverity, message: String) {
        self.issues.push(MessageIssue { code, severity, message, header_name: Some(name) });
    }
}

const SINGLETONS: [(HeaderId, &str); 14] = [
    (HeaderId::From, header_names::FROM),
    (HeaderId::Sender, header_names::SENDER),
    (HeaderId::ReplyTo, header_names::REPLY_TO),
    (HeaderId::To, header_names::TO),
    (HeaderId::Cc, header_names::CC),
    (HeaderId::Bcc, header_names::BCC),
    (HeaderId::Subject, header_names::SUBJECT),
    (HeaderId::Date, header_names::DATE),
    (HeaderId::MessageId, header_names::MESSAGE_ID),
    (HeaderId::InReplyTo, header_names::IN_REPLY_TO),
    (HeaderId::References, header_names::REFERENCES),
    (HeaderId::MimeVersion, header_names::MIME_VERSION),
    (HeaderId::ContentType, header_names::CONTENT_TYPE),
    (HeaderId::ContentTransferEncoding, header_names::CONTENT_TRANSFER_ENCODING),
];

pub fn validate(raw: &[u8], limits: &MimeLimits, options: &MessageValidationOptions) -> MessageValidation {
    let headers = HeaderList::parse_with(raw, limits);
    let mut result = MessageValidation {
        issues: Vec::new(),
        anomalies: headers.anomalies(),
        header_count: headers.len(),
        received_count: headers.count_of(HeaderId::Received),
        inspection: inspect(raw),
    };
    check_bytes(&mut result, &headers, limits);
    check_singletons(&mut result, &headers);
    check_from(&mut result, &headers, limits);
    check_date_and_id(&mut result, &headers);
    if result.received_count > options.max_received_headers {
        let message = format!("{} Received headers: probable mail loop.", result.received_count);
        let code = MessageIssueCode::TooManyReceivedHeaders;
        result.add_for(header_names::RECEIVED, code, IssueSeverity::Warning, message);
    }

    if options.check_mime_structure {
        check_mime_structure(&mut result, raw, limits);
    }

    result
}

fn check_bytes(result: &mut MessageValidation, headers: &HeaderList<'_>, limits: &MimeLimits) {
    use IssueSeverity::{Error, Info, Warning};
    let found = headers.anomalies();
    let inspection = result.inspection;
    if found.has_any(MimeAnomalies::NUL_IN_HEADERS) {
        result.add(MessageIssueCode::NulInHeaders, Error, "A NUL byte occurs in the headers.");
    }

    if headers.body().contains(&0) {
        result.anomalies |= MimeAnomalies::NUL_IN_BODY;
        result.add(MessageIssueCode::NulInBody, Warning, "A NUL byte occurs in the body.");
    }

    if inspection.has_bare_cr {
        let message = "A bare CR (not part of CRLF) occurs; receivers disagree on whether it is a line break.";
        result.add(MessageIssueCode::BareCarriageReturn, Error, message);
    }

    if inspection.has_bare_lf {
        result.add(MessageIssueCode::BareLineFeed, Warning, "A line ends with a bare LF instead of CRLF.");
    }

    if found.has_any(MimeAnomalies::HEADER_LINE_TOO_LONG) {
        let message = format!("A header line is longer than {} bytes.", limits.max_line_length);
        result.add(MessageIssueCode::HeaderLineTooLong, Error, message);
    }

    if inspection.longest_body_line > limits.max_line_length {
        result.anomalies |= MimeAnomalies::BODY_LINE_TOO_LONG;
        let message = format!("A body line is longer than {} bytes.", limits.max_line_length);
        result.add(MessageIssueCode::BodyLineTooLong, Warning, message);
    }

    if found.has_any(MimeAnomalies::MISSING_COLON) {
        let message = "A header line has no colon or an invalid field name.";
        result.add(MessageIssueCode::MalformedHeader, Error, message);
    }

    if found.has_any(MimeAnomalies::TOO_MANY_HEADERS) {
        let message = format!("More than {} header fields.", limits.max_header_count);
        result.add(MessageIssueCode::TooManyHeaders, Error, message);
    }

    if found.has_any(MimeAnomalies::HEADER_BLOCK_TOO_LARGE) {
        let message = format!("The header block is larger than {} bytes.", limits.max_header_bytes);
        result.add(MessageIssueCode::HeaderBlockTooLarge, Error, message);
    }

    if found.has_any(MimeAnomalies::NO_HEADER_BODY_SEPARATOR) {
        let message = "There is no empty line between the headers and the body.";
        result.add(MessageIssueCode::NoHeaderBodySeparator, Warning, message);
    }

    if inspection.has_non_ascii_headers {
        let message = "The headers contain non-ASCII bytes (SMTPUTF8 / RFC 6532).";
        result.add(MessageIssueCode::Utf8Headers, Info, message);
    }

    if inspection.has_non_ascii_body {
        result.anomalies |= MimeAnomalies::NON_ASCII_BODY;
        result.add(MessageIssueCode::EightBitBody, Info, "The body contains 8-bit data (8BITMIME).");
    }
}

fn check_singletons(result: &mut MessageValidation, headers: &HeaderList<'_>) {
    for (id, name) in SINGLETONS {
        if headers.count_of(id) > 1 {
            let message = format!("The {name} header occurs more than once.");
            result.add_for(name, MessageIssueCode::DuplicateSingletonHeader, IssueSeverity::Error, message);
        }
    }
}

fn check_from(result: &mut MessageValidation, headers: &HeaderList<'_>, limits: &MimeLimits) {
    let (code, severity, message) = match headers.first(HeaderId::From) {
        None => (MessageIssueCode::MissingFrom, IssueSeverity::Error, "There is no From header."),
        Some(from) => {
            let list = AddressList::from_header(from, limits);
            if !list.mailboxes().any(|mailbox| mailbox.is_valid()) {
                let message = "The From header contains no valid mailbox.";
                (MessageIssueCode::InvalidFrom, IssueSeverity::Error, message)
            } else if list.mailbox_count() > 1 && !headers.contains(HeaderId::Sender) {
                let message = "The From header has several mailboxes but there is no Sender header.";
                (MessageIssueCode::MultipleFromWithoutSender, IssueSeverity::Warning, message)
            } else {
                return;
            }
        }
    };
    result.add_for(header_names::FROM, code, severity, message.to_owned());
}

fn check_date_and_id(result: &mut MessageValidation, headers: &HeaderList<'_>) {
    match headers.first(HeaderId::Date) {
        None => {
            let message = "There is no Date header.".to_owned();
            result.add_for(header_names::DATE, MessageIssueCode::MissingDate, IssueSeverity::Info, message);
        }
        Some(header) if date::parse(&header.value_up_to(MAX_DATE_BYTES)).is_none() => {
            result.anomalies |= MimeAnomalies::INVALID_DATE;
            let message = "The Date header cannot be parsed.".to_owned();
            result.add_for(header_names::DATE, MessageIssueCode::InvalidDate, IssueSeverity::Warning, message);
        }
        Some(_) => {}
    }

    if !headers.contains(HeaderId::MessageId) {
        let message = "There is no Message-ID header.".to_owned();
        result.add_for(header_names::MESSAGE_ID, MessageIssueCode::MissingMessageId, IssueSeverity::Info, message);
    }
}

fn check_mime_structure(result: &mut MessageValidation, raw: &[u8], limits: &MimeLimits) {
    use IssueSeverity::{Error, Warning};
    let found = MimeMessage::parse_with(raw, limits).anomalies();
    result.anomalies |= found;
    let checks = [
        (MimeAnomalies::MISSING_BOUNDARY, Warning, "A multipart entity has no usable boundary.".to_owned()),
        (MimeAnomalies::MISSING_CLOSE_DELIMITER, Warning, "A multipart entity has no closing delimiter.".to_owned()),
        (MimeAnomalies::MAX_DEPTH_EXCEEDED, Error, format!("MIME nesting is deeper than {}.", limits.max_depth)),
        (MimeAnomalies::TOO_MANY_PARTS, Error, format!("More than {} MIME parts.", limits.max_parts)),
        (MimeAnomalies::DUPLICATE_BOUNDARY, Error, "A nested multipart reuses an ancestor's boundary.".to_owned()),
        (MimeAnomalies::UNKNOWN_TRANSFER_ENCODING, Warning, "An unknown Content-Transfer-Encoding.".to_owned()),
        (MimeAnomalies::INVALID_CONTENT_TYPE, Warning, "An unparsable Content-Type.".to_owned()),
    ];
    for (anomaly, severity, message) in checks {
        if found.has_any(anomaly) {
            result.add(MessageIssueCode::MimeStructure, severity, message);
        }
    }
}
