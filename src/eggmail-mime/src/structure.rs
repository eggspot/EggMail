use serde::{Deserialize, Serialize};

use crate::addresses::{AddressList, Mailbox};
use crate::content::{AttachmentInfo, MessageParts};
use crate::encoded_words;
use crate::header_list::HeaderList;
use crate::header_names::HeaderId;
use crate::limits::MimeLimits;
use crate::parameters::ParameterList;
use crate::part::{MimeMessage, MimePart};

const MAX_FIELD_BYTES: usize = 2048;
const MAX_ADDRESSES_PER_FIELD: usize = 1000;
const CONTENT_MD5: &str = "Content-MD5";
const CONTENT_LANGUAGE: &str = "Content-Language";
const CONTENT_LOCATION: &str = "Content-Location";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct AddressEntry {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub address: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MessageAddresses {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<AddressEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub sender: Vec<AddressEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub reply_to: Vec<AddressEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub to: Vec<AddressEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cc: Vec<AddressEntry>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub bcc: Vec<AddressEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct MessageEnvelope {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub addresses: MessageAddresses,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub in_reply_to: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DispositionStructure {
    pub kind: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PartStructure {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
    pub media_type: String,
    pub subtype: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parameters: Vec<(String, String)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub content_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub encoding: String,
    pub size: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lines: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disposition: Option<DispositionStructure>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub language: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attachment: Option<AttachmentStructure>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub envelope: Option<Box<MessageEnvelope>>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<PartStructure>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AttachmentStructure {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    pub size: usize,
    pub is_inline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct MessageStructure {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    pub root: PartStructure,
}

impl MessageAddresses {
    pub fn of(headers: &HeaderList<'_>, limits: &MimeLimits) -> Self {
        let addresses = |id| addresses_of(headers, id, limits);
        Self {
            from: addresses(HeaderId::From),
            sender: addresses(HeaderId::Sender),
            reply_to: addresses(HeaderId::ReplyTo),
            to: addresses(HeaderId::To),
            cc: addresses(HeaderId::Cc),
            bcc: addresses(HeaderId::Bcc),
        }
    }

    pub fn recipients(&self) -> impl Iterator<Item = &AddressEntry> {
        self.to.iter().chain(&self.cc).chain(&self.bcc)
    }
}

impl MessageEnvelope {
    pub fn of(headers: &HeaderList<'_>, limits: &MimeLimits) -> Self {
        let field = |id| short_value(headers, id);
        Self {
            date: field(HeaderId::Date),
            subject: field(HeaderId::Subject).map(|subject| encoded_words::decode(&subject).into_owned()),
            addresses: MessageAddresses::of(headers, limits),
            in_reply_to: field(HeaderId::InReplyTo),
            message_id: field(HeaderId::MessageId),
        }
    }
}

impl MessageStructure {
    pub fn of(message: &MimeMessage<'_>) -> Self {
        let parts = MessageParts::of(message);
        let outline = Outline { limits: message.limits(), has_html: parts.html.is_some(), attached: parts.attachments };
        Self {
            date: short_value(message.headers(), HeaderId::Date),
            root: outline.message_root(message.root(), ""),
        }
    }

    pub fn parts(&self) -> impl Iterator<Item = &PartStructure> {
        let mut waiting = vec![&self.root];
        std::iter::from_fn(move || {
            let part = waiting.pop()?;
            waiting.extend(part.children.iter().rev());
            Some(part)
        })
    }

    pub fn attachments(&self) -> impl Iterator<Item = (&PartStructure, &AttachmentStructure)> {
        self.parts().filter_map(|part| Some((part, part.attachment.as_ref()?)))
    }
}

pub fn find_part<'p, 'a>(message: &'p MimeMessage<'a>, section: &str) -> Option<&'p MimePart<'a>> {
    let mut holder = Some(message.root());
    let mut found = None;
    for number in section.split('.') {
        let number: usize = number.parse().ok()?;
        let current = holder?;
        let part = if current.is_multipart() {
            current.children().get(number.checked_sub(1)?)?
        } else if number == 1 {
            current
        } else {
            return None;
        };
        found = Some(part);
        holder = if part.is_multipart() {
            Some(part)
        } else {
            part.children().first().filter(|_| part.is_embedded_message())
        };
    }

    found
}

struct Outline<'m> {
    limits: &'m MimeLimits,
    has_html: bool,
    attached: Vec<&'m MimePart<'m>>,
}

impl Outline<'_> {
    fn message_root(&self, root: &MimePart<'_>, holder: &str) -> PartStructure {
        if root.is_multipart() {
            self.multipart(root, None, holder)
        } else {
            self.leaf(root, &numbered(holder, 1))
        }
    }

    fn part(&self, part: &MimePart<'_>, section: String) -> PartStructure {
        if part.is_multipart() {
            let holder = section.clone();
            self.multipart(part, Some(section), &holder)
        } else {
            self.leaf(part, &section)
        }
    }

    fn multipart(&self, part: &MimePart<'_>, section: Option<String>, holder: &str) -> PartStructure {
        let numbered_children = part.children().iter().zip(1..);
        let children = numbered_children.map(|(child, number)| self.part(child, numbered(holder, number))).collect();
        PartStructure { section, children, ..described(part) }
    }

    fn leaf(&self, part: &MimePart<'_>, section: &str) -> PartStructure {
        let embedded = part.children().first().filter(|_| part.is_embedded_message());
        let is_attached = self.attached.iter().any(|attached| std::ptr::eq(*attached, part));
        PartStructure {
            section: Some(section.to_owned()),
            lines: (part.content_type().is_text() || embedded.is_some()).then(|| line_count(part.body())),
            attachment: is_attached.then(|| self.attachment_of(part)),
            envelope: embedded.map(|message| Box::new(MessageEnvelope::of(message.headers(), self.limits))),
            children: embedded.map(|message| self.message_root(message, section)).into_iter().collect(),
            ..described(part)
        }
    }

    fn attachment_of(&self, part: &MimePart<'_>) -> AttachmentStructure {
        let info = AttachmentInfo::of(part);
        AttachmentStructure {
            is_inline: self.has_html && info.is_inline && info.content_id.is_some(),
            file_name: info.file_name,
            size: info.size,
        }
    }
}

fn numbered(holder: &str, number: usize) -> String {
    if holder.is_empty() { number.to_string() } else { format!("{holder}.{number}") }
}

fn described(part: &MimePart<'_>) -> PartStructure {
    let (headers, content_type) = (part.headers(), part.content_type());
    let named = |name| headers.first_named(name).and_then(|header| cleaned(&header.value_up_to(MAX_FIELD_BYTES)));
    let languages = named(CONTENT_LANGUAGE).unwrap_or_default();
    PartStructure {
        media_type: content_type.media_type().to_owned(),
        subtype: content_type.subtype().to_owned(),
        parameters: pairs_of(content_type.parameters()),
        content_id: short_value(headers, HeaderId::ContentId),
        description: short_value(headers, HeaderId::ContentDescription),
        encoding: part.transfer_encoding().token().to_owned(),
        size: part.body().len(),
        md5: named(CONTENT_MD5),
        disposition: part.disposition().map(|disposition| DispositionStructure {
            kind: disposition.disposition().to_owned(),
            parameters: pairs_of(disposition.parameters()),
        }),
        language: languages.split(',').filter_map(cleaned).collect(),
        location: named(CONTENT_LOCATION),
        ..PartStructure::default()
    }
}

fn pairs_of(parameters: &ParameterList) -> Vec<(String, String)> {
    parameters.iter().map(|parameter| (parameter.name.clone(), parameter.value.clone())).collect()
}

fn addresses_of(headers: &HeaderList<'_>, id: HeaderId, limits: &MimeLimits) -> Vec<AddressEntry> {
    let Some(header) = headers.first(id) else {
        return Vec::new();
    };
    let list = AddressList::from_header(header, limits);
    let entry = |mailbox: &Mailbox| AddressEntry {
        name: mailbox.display_name().and_then(cleaned),
        address: cleaned(mailbox.addr_spec()).unwrap_or_default(),
    };
    list.mailboxes().map(entry).filter(|entry| !entry.address.is_empty()).take(MAX_ADDRESSES_PER_FIELD).collect()
}

fn short_value(headers: &HeaderList<'_>, id: HeaderId) -> Option<String> {
    cleaned(&headers.first(id)?.value_up_to(MAX_FIELD_BYTES))
}

fn cleaned(text: &str) -> Option<String> {
    let visible: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let visible = visible.trim();
    (!visible.is_empty()).then(|| visible.to_owned())
}

fn line_count(body: &[u8]) -> usize {
    let ends = memchr::memchr_iter(b'\n', body).count();
    ends + usize::from(!body.is_empty() && !body.ends_with(b"\n"))
}
