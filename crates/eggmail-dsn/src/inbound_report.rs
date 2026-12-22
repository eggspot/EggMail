use std::collections::HashMap;

use eggmail_mime::header_list::HeaderList;
use eggmail_mime::header_names::HeaderId;
use eggmail_mime::limits::MimeLimits;
use eggmail_mime::part::{MimeMessage, MimePart};

pub const MAX_RECIPIENTS: usize = 100;
pub const MAX_FIELD_CHARACTERS: usize = 1024;

const MAX_STATUS_BYTES: usize = 256 * 1024;
const MAX_FEEDBACK_BYTES: usize = 64 * 1024;
const MAX_STATUS_DIGITS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InboundReport {
    pub content: ReportContent,
    pub is_auto_generated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReportContent {
    Unrecognized,
    DeliveryStatus(DeliveryStatus),
    Feedback(FeedbackReport),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeliveryStatus {
    pub reporting_mta: Option<String>,
    pub recipients: Vec<RecipientStatus>,
    pub original_message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipientStatus {
    pub final_recipient: Option<String>,
    pub original_recipient: Option<String>,
    pub action: String,
    pub status: Option<String>,
    pub diagnostic: Option<String>,
    pub remote_mta: Option<String>,
    pub will_retry_until: Option<String>,
}

impl RecipientStatus {
    pub fn is_permanent_failure(&self) -> bool {
        self.is_failure_of_class('5')
    }

    pub fn is_transient_failure(&self) -> bool {
        self.is_failure_of_class('4')
    }

    pub fn is_delay(&self) -> bool {
        self.action == "delayed"
    }

    fn is_failure_of_class(&self, class: char) -> bool {
        self.action == "failed" && self.status.as_deref().is_some_and(|status| status.starts_with(class))
    }

    fn read(fields: &Fields) -> Option<Self> {
        let action = clean(fields.get("action")?)?.to_lowercase();
        Some(Self {
            final_recipient: fields.typed("final-recipient"),
            original_recipient: fields.typed("original-recipient"),
            action: first_word(&action).to_owned(),
            status: fields.cleaned("status").and_then(|status| enhanced_status(&status)),
            diagnostic: fields.typed("diagnostic-code"),
            remote_mta: fields.typed("remote-mta"),
            will_retry_until: fields.cleaned("will-retry-until"),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FeedbackReport {
    pub feedback_type: Option<String>,
    pub original_recipient: Option<String>,
    pub source_ip: Option<String>,
    pub original_message_id: Option<String>,
}

impl InboundReport {
    pub fn parse(message: &[u8], limits: &MimeLimits) -> Self {
        let message = MimeMessage::parse_with(message, limits);
        Self {
            content: read_content(message.root()).unwrap_or(ReportContent::Unrecognized),
            is_auto_generated: is_auto_generated(message.headers()),
        }
    }

    pub fn delivery_status(&self) -> Option<&DeliveryStatus> {
        match &self.content {
            ReportContent::DeliveryStatus(status) => Some(status),
            ReportContent::Feedback(_) | ReportContent::Unrecognized => None,
        }
    }

    pub fn feedback(&self) -> Option<&FeedbackReport> {
        match &self.content {
            ReportContent::Feedback(feedback) => Some(feedback),
            ReportContent::DeliveryStatus(_) | ReportContent::Unrecognized => None,
        }
    }
}

fn is_auto_generated(headers: &HeaderList<'_>) -> bool {
    headers.first_value_named("Auto-Submitted").is_some_and(|value| {
        let starts_with_no = value.trim().get(..2).is_some_and(|start| start.eq_ignore_ascii_case("no"));
        !starts_with_no
    })
}

fn read_content(root: &MimePart<'_>) -> Option<ReportContent> {
    if !root.content_type().matches("multipart", "report") {
        return None;
    }

    let report_type = root.content_type().parameters().get("report-type")?.trim().to_ascii_lowercase();
    match report_type.as_str() {
        "delivery-status" => read_delivery_status(root).map(ReportContent::DeliveryStatus),
        "feedback-report" => read_feedback(root).map(ReportContent::Feedback),
        _ => None,
    }
}

fn read_delivery_status(root: &MimePart<'_>) -> Option<DeliveryStatus> {
    const STATUS_TYPES: &[(&str, &str)] = &[("message", "delivery-status"), ("message", "global-delivery-status")];
    const ORIGINAL_TYPES: &[(&str, &str)] = &[
        ("message", "rfc822"),
        ("message", "global"),
        ("message", "global-headers"),
        ("text", "rfc822-headers"),
    ];
    let groups = read_field_groups(&first_part(root, STATUS_TYPES)?.text(MAX_STATUS_BYTES).text);
    let (message_fields, recipient_groups) = groups.split_first()?;
    Some(DeliveryStatus {
        reporting_mta: message_fields.typed("reporting-mta"),
        recipients: recipient_groups.iter().filter_map(RecipientStatus::read).take(MAX_RECIPIENTS).collect(),
        original_message_id: original_message_id(root, ORIGINAL_TYPES),
    })
}

fn read_feedback(root: &MimePart<'_>) -> Option<FeedbackReport> {
    const FEEDBACK_TYPES: &[(&str, &str)] = &[("message", "feedback-report")];
    const ORIGINAL_TYPES: &[(&str, &str)] = &[("message", "rfc822"), ("text", "rfc822-headers")];
    let groups = read_field_groups(&first_part(root, FEEDBACK_TYPES)?.text(MAX_FEEDBACK_BYTES).text);
    let fields = groups.first()?;
    let original_recipient = fields.get("original-rcpt-to").map(|value| value.trim_matches(['<', '>', ' ']));
    Some(FeedbackReport {
        feedback_type: fields.cleaned("feedback-type").map(|value| value.to_lowercase()),
        original_recipient: original_recipient.and_then(clean),
        source_ip: fields.cleaned("source-ip"),
        original_message_id: original_message_id(root, ORIGINAL_TYPES)
            .or_else(|| fields.cleaned("original-envelope-id")),
    })
}

fn has_one_of(part: &MimePart<'_>, types: &[(&str, &str)]) -> bool {
    types.iter().any(|(media_type, subtype)| part.content_type().matches(media_type, subtype))
}

fn first_part<'p, 'a>(root: &'p MimePart<'a>, types: &[(&str, &str)]) -> Option<&'p MimePart<'a>> {
    root.children().iter().find(|part| has_one_of(part, types))
}

fn original_message_id(root: &MimePart<'_>, types: &[(&str, &str)]) -> Option<String> {
    root.children().iter().filter(|part| has_one_of(part, types)).find_map(|part| {
        let embedded = part.children().first().filter(|_| part.is_embedded_message());
        match embedded {
            Some(message) => message_id(message.headers()),
            None => message_id(&HeaderList::parse(&part.decoded_body())),
        }
    })
}

fn message_id(headers: &HeaderList<'_>) -> Option<String> {
    headers.first_value(HeaderId::MessageId).and_then(|value| clean(&value))
}

#[derive(Debug, Default)]
struct Fields {
    values: HashMap<String, String>,
}

impl Fields {
    fn get(&self, name: &str) -> Option<&str> {
        self.values.get(name).map(String::as_str)
    }

    fn cleaned(&self, name: &str) -> Option<String> {
        self.get(name).and_then(clean)
    }

    fn typed(&self, name: &str) -> Option<String> {
        let value = self.get(name)?;
        clean(value.split_once(';').map_or(value, |(_, address)| address))
    }

    fn add(&mut self, name: String, value: &str) -> bool {
        if self.values.contains_key(&name) {
            return false;
        }

        self.values.insert(name, value.to_owned());
        true
    }

    fn continue_value(&mut self, name: &str, continuation: &str) {
        if let Some(value) = self.values.get_mut(name).filter(|value| value.len() < MAX_FIELD_CHARACTERS) {
            value.push(' ');
            value.push_str(continuation);
        }
    }
}

fn read_field_groups(text: &str) -> Vec<Fields> {
    let mut groups = Vec::new();
    let mut current = Fields::default();
    let mut open_field: Option<String> = None;
    for line in text.split('\n') {
        let line = line.trim_end_matches('\r');
        if line.is_empty() {
            open_field = None;
            if !current.values.is_empty() {
                groups.push(std::mem::take(&mut current));
            }

            continue;
        }

        if let Some(name) = open_field.as_deref().filter(|_| line.starts_with([' ', '\t'])) {
            current.continue_value(name, line.trim());
            continue;
        }

        open_field = line.split_once(':').filter(|(name, _)| !name.is_empty()).and_then(|(name, value)| {
            let name = name.trim().to_lowercase();
            current.add(name.clone(), value.trim()).then_some(name)
        });
    }

    if !current.values.is_empty() {
        groups.push(current);
    }

    groups
}

fn enhanced_status(text: &str) -> Option<String> {
    let status = first_word(text);
    let parts: Vec<&str> = status.split('.').collect();
    let &[class, subject, detail] = parts.as_slice() else {
        return None;
    };
    let is_number = |part: &str| {
        (1..=MAX_STATUS_DIGITS).contains(&part.len()) && part.bytes().all(|byte| byte.is_ascii_digit())
    };
    let is_valid = matches!(class, "2" | "4" | "5") && is_number(subject) && is_number(detail);
    is_valid.then(|| status.to_owned())
}

fn first_word(text: &str) -> &str {
    text.split(' ').next().unwrap_or(text)
}

fn clean(text: &str) -> Option<String> {
    let printable: String =
        text.chars().take(MAX_FIELD_CHARACTERS).map(|c| if c.is_control() { ' ' } else { c }).collect();
    let printable = printable.trim();
    (!printable.is_empty()).then(|| printable.to_owned())
}
