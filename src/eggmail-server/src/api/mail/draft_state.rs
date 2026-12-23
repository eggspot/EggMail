#[cfg(test)]
mod tests;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_mime::{AddressEntry, HeaderList, MessageAddresses, MimeLimits};
use eggmail_storage::records::MailFlags;
use serde::{Deserialize, Serialize};

pub const HEADER: &str = "X-EggMail-Draft";
const CHARS_PER_WORD: usize = 64;
const LONGEST_HEADER: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OriginalAction {
    Reply,
    Forward,
}

impl OriginalAction {
    pub fn mark(self) -> MailFlags {
        match self {
            Self::Reply => MailFlags::ANSWERED,
            Self::Forward => MailFlags::FORWARDED,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DraftOriginal {
    pub id: String,
    pub action: OriginalAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct DraftState {
    pub to: Vec<String>,
    pub cc: Vec<String>,
    pub bcc: Vec<String>,
    pub original: Option<DraftOriginal>,
    #[serde(rename = "agentId", skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
}

impl DraftState {
    pub fn to_header(&self) -> String {
        let json = serde_json::to_vec(self).expect("a draft holds only text");
        let mut header = String::new();
        for (position, character) in STANDARD.encode(json).chars().enumerate() {
            if position > 0 && position % CHARS_PER_WORD == 0 {
                header.push(' ');
            }

            header.push(character);
        }

        header
    }

    pub fn of(headers: &HeaderList<'_>, limits: &MimeLimits) -> Self {
        Self::of_header(headers).unwrap_or_else(|| Self::of_addresses(&MessageAddresses::of(headers, limits)))
    }

    fn of_header(headers: &HeaderList<'_>) -> Option<Self> {
        let value = headers.first_named(HEADER)?.value_up_to(LONGEST_HEADER);
        let encoded: String = value.split_ascii_whitespace().collect();
        serde_json::from_slice(&STANDARD.decode(encoded).ok()?).ok()
    }

    fn of_addresses(addresses: &MessageAddresses) -> Self {
        let written = |entries: &[AddressEntry]| entries.iter().map(written).collect();
        Self {
            to: written(&addresses.to),
            cc: written(&addresses.cc),
            bcc: written(&addresses.bcc),
            original: None,
            agent_id: None,
        }
    }
}

pub fn written(entry: &AddressEntry) -> String {
    match &entry.name {
        Some(name) => {
            let name = name.replace('\\', "\\\\").replace('"', "\\\"");
            format!("\"{name}\" <{}>", entry.address)
        }
        None => entry.address.clone(),
    }
}
