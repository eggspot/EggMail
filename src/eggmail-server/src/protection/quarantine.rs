use eggmail_storage::records::InboundMessage;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

const LONGEST_DETAIL: usize = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldReason {
    Virus,
    DangerousFile,
    CompanyRule,
    Moderation,
}

impl HeldReason {
    pub fn name(self) -> &'static str {
        match self {
            Self::Virus => "virus",
            Self::DangerousFile => "dangerous_file",
            Self::CompanyRule => "company_rule",
            Self::Moderation => "moderation",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldBecause {
    pub reason: HeldReason,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldFor {
    Mailbox,
    Group,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldNote {
    #[serde(flatten)]
    pub because: HeldBecause,
    pub held_for: HeldFor,
    pub is_spam: bool,
}

impl HeldBecause {
    pub fn virus(name: &str) -> Self {
        Self::new(HeldReason::Virus, Some(name))
    }

    pub fn dangerous_file(name: &str) -> Self {
        Self::new(HeldReason::DangerousFile, Some(name))
    }

    pub fn rule(name: &str) -> Self {
        Self::new(HeldReason::CompanyRule, Some(name))
    }

    pub fn moderation() -> Self {
        Self::new(HeldReason::Moderation, None)
    }

    pub fn new(reason: HeldReason, detail: Option<&str>) -> Self {
        Self { reason, detail: detail.map(|detail| detail.chars().take(LONGEST_DETAIL).collect()) }
    }

    pub fn is_harmful(&self) -> bool {
        matches!(self.reason, HeldReason::Virus | HeldReason::DangerousFile)
    }
}

impl HeldNote {
    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn of(message: &InboundMessage) -> Option<Self> {
        message.action_note.as_deref().and_then(|note| serde_json::from_str(note).ok())
    }
}

pub fn place_of(message: &InboundMessage) -> Option<(HeldFor, Uuid)> {
    Some((HeldNote::of(message)?.held_for, message.route_id?))
}
