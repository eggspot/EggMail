use serde::{Deserialize, Serialize};

use super::facts::MessageFacts;

const LONGEST_VALUE: usize = 500;
const LONGEST_HEADER_NAME: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Test {
    Contains,
    ContainsNot,
    Is,
    BeginsWith,
    EndsWith,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "look", rename_all = "snake_case", rename_all_fields = "camelCase", deny_unknown_fields)]
pub enum Condition {
    From { test: Test, value: String },
    Recipient { test: Test, value: String },
    Subject { test: Test, value: String },
    Body { test: Test, value: String },
    Header { name: String, test: Test, value: String },
    AttachmentName { test: Test, value: String },
    HasAttachment { value: bool },
    IsExternal { value: bool },
    IsFromList { value: bool },
    LargerThan { bytes: u64 },
}

impl Test {
    fn matches(self, text: &str, wanted: &str) -> bool {
        let text = text.to_lowercase();
        let wanted = wanted.trim().to_lowercase();
        match self {
            Self::Contains => text.contains(&wanted),
            Self::ContainsNot => !text.contains(&wanted),
            Self::Is => text.trim() == wanted,
            Self::BeginsWith => text.trim_start().starts_with(&wanted),
            Self::EndsWith => text.trim_end().ends_with(&wanted),
        }
    }

    fn matches_any<'t>(self, texts: impl IntoIterator<Item = &'t str>, wanted: &str) -> bool {
        let mut texts = texts.into_iter();
        match self {
            Self::ContainsNot => texts.all(|text| self.matches(text, wanted)),
            _ => texts.any(|text| self.matches(text, wanted)),
        }
    }
}

impl Condition {
    pub fn is_met(&self, facts: &MessageFacts<'_>) -> bool {
        match self {
            Self::From { test, value } => test.matches_any(facts.from(), value),
            Self::Recipient { test, value } => test.matches_any(facts.recipients(), value),
            Self::Subject { test, value } => test.matches(facts.subject(), value),
            Self::Body { test, value } => test.matches(facts.body(), value),
            Self::Header { name, test, value } => {
                test.matches_any(facts.header(name).iter().map(String::as_str), value)
            }
            Self::AttachmentName { test, value } => test.matches_any(facts.file_names(), value),
            Self::HasAttachment { value } => facts.has_attachment() == *value,
            Self::IsExternal { value } => facts.is_external() == *value,
            Self::IsFromList { value } => facts.is_from_list() == *value,
            Self::LargerThan { bytes } => facts.size() > *bytes,
        }
    }

    pub fn problem(&self) -> Option<String> {
        let value = match self {
            Self::From { value, .. }
            | Self::Recipient { value, .. }
            | Self::Subject { value, .. }
            | Self::Body { value, .. }
            | Self::Header { value, .. }
            | Self::AttachmentName { value, .. } => value,
            Self::HasAttachment { .. }
            | Self::IsExternal { .. }
            | Self::IsFromList { .. }
            | Self::LargerThan { .. } => return None,
        };
        if value.trim().is_empty() || value.chars().count() > LONGEST_VALUE {
            return Some(format!("Write what to look for: 1 to {LONGEST_VALUE} characters."));
        }

        match self {
            Self::Header { name, .. } if !is_header_name(name) => {
                Some(format!("'{name}' is not the name of a header."))
            }
            _ => None,
        }
    }
}

fn is_header_name(name: &str) -> bool {
    (1..=LONGEST_HEADER_NAME).contains(&name.len()) && name.bytes().all(|byte| byte.is_ascii_graphic() && byte != b':')
}
