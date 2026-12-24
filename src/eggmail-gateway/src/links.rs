use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRequest {
    pub name: String,
    pub secret_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkRequested {
    pub code: String,
    pub approval_url: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LinkDetails {
    #[serde(with = "uuid::serde::simple")]
    pub id: Uuid,
    pub name: String,
    pub domain: String,
    pub is_shared: bool,
    pub addresses: Vec<String>,
    pub submission_host: String,
    pub submission_port: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WantedAddresses {
    pub addresses: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldAddresses {
    pub addresses: Vec<String>,
    pub taken: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandlingOutcome {
    Stored,
    Later,
    Undeliverable,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HandlingReport {
    pub outcome: HandlingOutcome,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl HandlingReport {
    pub fn stored() -> Self {
        Self { outcome: HandlingOutcome::Stored, reason: None }
    }

    pub fn later(reason: impl Into<String>) -> Self {
        Self { outcome: HandlingOutcome::Later, reason: Some(reason.into()) }
    }

    pub fn undeliverable(reason: impl Into<String>) -> Self {
        Self { outcome: HandlingOutcome::Undeliverable, reason: Some(reason.into()) }
    }
}
