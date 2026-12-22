use std::fmt::Write as _;

use eggmail_core::ids;
use eggmail_core::timestamps::iso_milliseconds;
use eggmail_http_client::{HeaderMap, HeaderName, HeaderValue};
use eggmail_mime::{AddressList, AttachmentInfo, HeaderId, MimeMessage};
use eggmail_storage::records::{InboundAuthResults, InboundDmarcDisposition, InboundMessage, InboundVerdict};
use eggmail_webhooks::events::INBOUND_MESSAGE_RECEIVED;
use serde::Serialize;
use uuid::Uuid;

use crate::inbound::message_content::{ReadableHeader, ReadableMessage};

pub const MAX_ATTACHMENTS: usize = 200;
pub const MAX_PAYLOAD_BYTES: usize = 4 * 1024 * 1024;
const MAX_ADDRESSES: usize = 100;
const MAX_ADDRESS_CHARS: usize = 400;
const MAX_REFERENCES: usize = 50;
const MAX_REFERENCE_CHARS: usize = 998;
const MAX_LISTED_HEADER_BYTES: usize = 256 * 1024;
const MAX_PLAIN_VALUE_CHARS: usize = 1024;
const PLAIN_PUNCTUATION: &[u8] = b"-._~@+:,;=!$'()*/";

#[derive(Debug, Clone, Copy)]
pub struct PayloadLimits<'a> {
    pub max_text_bytes: usize,
    pub max_payload_bytes: usize,
    pub api_base_url: Option<&'a str>,
}

#[derive(Serialize)]
struct Payload<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    event_type: &'static str,
    timestamp: &'a str,
    data: Data<'a>,
}

#[derive(Serialize)]
struct Data<'a> {
    inbound_id: String,
    domain: &'a str,
    route_id: Option<String>,
    received_at: &'a str,
    size: i64,
    dmarc_flagged: bool,
    #[serde(skip_serializing_if = "is_zero")]
    retry_generation: i64,
    connection: Connection<'a>,
    envelope: Envelope<'a>,
    auth: Auth<'a>,
    message: Content<'a>,
    attachments: Vec<Attachment<'a>>,
    raw_url: String,
}

#[derive(Serialize)]
struct Connection<'a> {
    remote_ip: &'a str,
    helo: Option<&'a str>,
    tls: bool,
}

#[derive(Serialize)]
struct Envelope<'a> {
    from: &'a str,
    to: &'a str,
}

#[derive(Serialize)]
struct Auth<'a> {
    spf: DomainVerdict<'a>,
    spf_helo: Verdict,
    dkim: DomainVerdict<'a>,
    dmarc: PolicyVerdict<'a>,
    arc: Verdict,
}

#[derive(Serialize)]
struct Verdict {
    result: &'static str,
}

#[derive(Serialize)]
struct DomainVerdict<'a> {
    result: &'static str,
    domain: Option<&'a str>,
}

#[derive(Serialize)]
struct PolicyVerdict<'a> {
    result: &'static str,
    policy: Option<&'a str>,
}

#[derive(Serialize)]
struct Content<'a> {
    message_id: Option<&'a str>,
    subject: Option<&'a str>,
    from: Option<&'a str>,
    to: Vec<String>,
    cc: Vec<String>,
    reply_to: Option<String>,
    date: Option<&'a str>,
    in_reply_to: Option<&'a str>,
    references: Vec<String>,
    text: Option<&'a str>,
    html: Option<&'a str>,
    headers: Vec<Header<'a>>,
    truncated: bool,
}

#[derive(Serialize)]
struct Header<'a> {
    name: &'a str,
    value: &'a str,
}

#[derive(Serialize)]
struct Attachment<'a> {
    index: usize,
    filename: Option<&'a str>,
    content_type: &'a str,
    size: usize,
    content_id: Option<&'a str>,
    disposition: &'static str,
    url: String,
}

impl Payload<'_> {
    fn to_json(&self) -> Vec<u8> {
        serde_json::to_vec(self).expect("a payload holds only text, numbers and flags")
    }
}

impl<'a> Auth<'a> {
    fn of(results: &'a InboundAuthResults) -> Self {
        let verdict = |verdict: InboundVerdict| Verdict { result: verdict.name() };
        Self {
            spf: DomainVerdict { result: results.spf.name(), domain: results.spf_domain.as_deref() },
            spf_helo: verdict(results.spf_helo),
            dkim: DomainVerdict { result: results.dkim.name(), domain: results.dkim_domain.as_deref() },
            dmarc: PolicyVerdict { result: results.dmarc.name(), policy: results.dmarc_policy.as_deref() },
            arc: verdict(results.arc),
        }
    }
}

impl<'a> Content<'a> {
    fn of(parsed: &MimeMessage<'_>, readable: &'a ReadableMessage<'_>, recorded_subject: Option<&'a str>) -> Self {
        let reply_to = addresses(parsed, HeaderId::ReplyTo);
        let headers = listed_headers(&readable.headers);
        Self {
            message_id: readable.first_value("Message-ID"),
            subject: readable.first_value("Subject").or(recorded_subject),
            from: readable.first_value("From"),
            to: addresses(parsed, HeaderId::To),
            cc: addresses(parsed, HeaderId::Cc),
            reply_to: (!reply_to.is_empty()).then(|| reply_to.join(", ")),
            date: readable.first_value("Date"),
            in_reply_to: readable.first_value("In-Reply-To"),
            references: references(readable.first_value("References").unwrap_or_default()),
            text: readable.text.as_deref(),
            html: readable.html.as_deref(),
            truncated: readable.is_truncated || headers.len() < readable.headers.len(),
            headers,
        }
    }

    fn drop_html(&mut self) {
        self.truncated |= self.html.take().is_some();
    }

    fn drop_text(&mut self) {
        self.truncated |= self.text.take().is_some();
    }
}

impl<'a> Attachment<'a> {
    fn of(message_id: Uuid, index: usize, info: &'a AttachmentInfo, api_base_url: Option<&str>) -> Self {
        Self {
            index,
            filename: info.file_name.as_deref(),
            content_type: &info.content_type,
            size: info.size,
            content_id: info.content_id.as_deref(),
            disposition: disposition_name(info),
            url: attachment_url(message_id, index, api_base_url),
        }
    }
}

pub fn webhook_id(message_id: Uuid, retry_generation: i64) -> String {
    let id = ids::compact(message_id);
    if retry_generation > 0 { format!("evt_{id}-{retry_generation}") } else { format!("evt_{id}") }
}

pub fn disposition_name(attachment: &AttachmentInfo) -> &'static str {
    if attachment.is_inline { "inline" } else { "attachment" }
}

pub fn raw_url(message_id: Uuid, api_base_url: Option<&str>) -> String {
    message_url(message_id, api_base_url) + "/raw"
}

pub fn attachment_url(message_id: Uuid, index: usize, api_base_url: Option<&str>) -> String {
    format!("{}/attachments/{index}", message_url(message_id, api_base_url))
}

fn message_url(message_id: Uuid, api_base_url: Option<&str>) -> String {
    let base = api_base_url.unwrap_or_default().trim_end_matches('/');
    format!("{base}/api/v1/inbound/messages/{}", ids::compact(message_id))
}

pub fn json(message: &InboundMessage, raw: &[u8], webhook_id: &str, limits: PayloadLimits<'_>) -> Vec<u8> {
    let parsed = MimeMessage::parse(raw);
    let readable = ReadableMessage::of(&parsed, limits.max_text_bytes);
    let received_at = iso_milliseconds(message.received_at);
    let attachments = readable.attachments.iter().take(MAX_ATTACHMENTS).enumerate();
    let mut payload = Payload {
        id: webhook_id,
        event_type: INBOUND_MESSAGE_RECEIVED,
        timestamp: &received_at,
        data: Data {
            inbound_id: ids::compact(message.id),
            domain: &message.domain,
            route_id: message.route_id.map(ids::compact),
            received_at: &received_at,
            size: message.size,
            dmarc_flagged: is_flagged(message),
            retry_generation: message.retry_generation,
            connection: Connection {
                remote_ip: &message.remote_address,
                helo: message.helo.as_deref(),
                tls: message.tls_used,
            },
            envelope: Envelope { from: &message.envelope_from, to: &message.envelope_to },
            auth: Auth::of(&message.auth),
            message: Content::of(&parsed, &readable, message.subject.as_deref()),
            attachments: attachments
                .map(|(index, info)| Attachment::of(message.id, index, info, limits.api_base_url))
                .collect(),
            raw_url: raw_url(message.id, limits.api_base_url),
        },
    };
    let mut json = payload.to_json();
    for shorten in [Content::drop_html, Content::drop_text] {
        if json.len() <= limits.max_payload_bytes {
            break;
        }

        shorten(&mut payload.data.message);
        json = payload.to_json();
    }

    json
}

pub fn raw_headers(message: &InboundMessage) -> HeaderMap {
    let auth = &message.auth;
    let headers = [
        ("eggmail-inbound-id", ids::compact(message.id)),
        ("eggmail-envelope-from", header_value(&message.envelope_from)),
        ("eggmail-envelope-to", header_value(&message.envelope_to)),
        ("eggmail-remote-ip", header_value(&message.remote_address)),
        ("eggmail-spf", auth.spf.name().to_owned()),
        ("eggmail-dkim", auth.dkim.name().to_owned()),
        ("eggmail-dmarc", auth.dmarc.name().to_owned()),
        ("eggmail-arc", auth.arc.name().to_owned()),
        ("eggmail-dmarc-flagged", is_flagged(message).to_string()),
    ];
    let to_header = |(name, value): (&'static str, String)| {
        (HeaderName::from_static(name), HeaderValue::try_from(value).expect("the value is plain ASCII"))
    };
    headers.map(to_header).into_iter().collect()
}

pub fn header_value(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len());
    for byte in shortened(text, MAX_PLAIN_VALUE_CHARS).bytes() {
        if byte.is_ascii_alphanumeric() || PLAIN_PUNCTUATION.contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            let _ = write!(encoded, "%{byte:02X}");
        }
    }

    encoded
}

fn is_flagged(message: &InboundMessage) -> bool {
    message.disposition == InboundDmarcDisposition::Flagged
}

fn addresses(message: &MimeMessage<'_>, header: HeaderId) -> Vec<String> {
    let Some(field) = message.headers().first(header) else {
        return Vec::new();
    };
    let addresses = AddressList::from_header(field, message.limits());
    let texts = addresses.mailboxes().map(|mailbox| shortened(&mailbox.to_string(), MAX_ADDRESS_CHARS));
    texts.take(MAX_ADDRESSES).collect()
}

fn references(field: &str) -> Vec<String> {
    let tokens = field.split_ascii_whitespace().take(MAX_REFERENCES);
    tokens.map(|token| shortened(token, MAX_REFERENCE_CHARS)).collect()
}

fn listed_headers(headers: &[ReadableHeader]) -> Vec<Header<'_>> {
    let mut length = 0;
    let fits = headers.iter().take_while(|header| {
        length += header.name.len() + header.value.len();
        length <= MAX_LISTED_HEADER_BYTES
    });
    fits.map(|header| Header { name: &header.name, value: &header.value }).collect()
}

fn shortened(text: &str, max_chars: usize) -> String {
    text.chars().take(max_chars).collect()
}

fn is_zero(count: &i64) -> bool {
    *count == 0
}
