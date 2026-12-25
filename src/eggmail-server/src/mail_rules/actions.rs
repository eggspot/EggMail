use eggmail_core::EmailAddress;
use serde::{Deserialize, Serialize};

const LONGEST_TEXT: usize = 4000;
const LONGEST_NOTE: usize = 60;
const LONGEST_REPLY: usize = 200;
const MOST_ADDRESSES: usize = 5;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum PersonalAction {
    MoveTo { folder_id: String },
    Label { label_id: String },
    MarkRead,
    Flag,
    Delete,
    NeverSpam,
    Forward { addresses: Vec<String> },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum CompanyAction {
    Refuse { text: String },
    Hold,
    TreatAsSpam,
    AddText { at_top: bool, text: String },
    AddToSubject { text: String },
    CopyTo { addresses: Vec<String> },
}

impl PersonalAction {
    pub fn problem(&self) -> Option<String> {
        match self {
            Self::Forward { addresses } => problem_of_addresses(addresses),
            _ => None,
        }
    }
}

impl CompanyAction {
    pub fn problem(&self) -> Option<String> {
        match self {
            Self::Refuse { text } => problem_of_text(text, LONGEST_REPLY)
                .or_else(|| (!text.is_ascii()).then(|| "Mail servers understand only plain ASCII text.".to_owned())),
            Self::AddText { text, .. } => problem_of_text(text, LONGEST_TEXT),
            Self::AddToSubject { text } => problem_of_text(text, LONGEST_NOTE),
            Self::CopyTo { addresses } => problem_of_addresses(addresses),
            Self::Hold | Self::TreatAsSpam => None,
        }
    }
}

pub fn problem_of_addresses(addresses: &[String]) -> Option<String> {
    if addresses.is_empty() || addresses.len() > MOST_ADDRESSES {
        return Some(format!("Name 1 to {MOST_ADDRESSES} addresses."));
    }

    let is_usable = |address: &&String| {
        EmailAddress::parse(address, true).is_ok_and(|address| !address.is_null() && !address.is_address_literal())
    };
    addresses.iter().find(|address| !is_usable(address)).map(|address| format!("{address} is not an address."))
}

fn problem_of_text(text: &str, longest: usize) -> Option<String> {
    let length = text.trim().chars().count();
    let has_control = text.chars().any(|character| character.is_control() && character != '\n');
    (length == 0 || length > longest || has_control).then(|| format!("Write a text of 1 to {longest} characters."))
}
