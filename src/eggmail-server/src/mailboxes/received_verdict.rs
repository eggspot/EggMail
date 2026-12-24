use eggmail_storage::records::InboundAuthResults;
use serde::{Deserialize, Serialize};

use super::mail_content::json_of;
use crate::spam_filter::SpamVerdict;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpamReason {
    Dmarc,
    Filter,
    Blocklist,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReceivedVerdict {
    pub spf: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spf_domain: Option<String>,
    pub dkim: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dkim_domain: Option<String>,
    pub dmarc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dmarc_policy: Option<String>,
    pub arc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spam_score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spam_required_score: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spam_reason: Option<SpamReason>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub is_external: bool,
}

impl ReceivedVerdict {
    pub fn new(auth: &InboundAuthResults, spam: Option<SpamVerdict>, spam_reason: Option<SpamReason>) -> Self {
        Self {
            spf: auth.spf.name().to_owned(),
            spf_domain: auth.spf_domain.clone(),
            dkim: auth.dkim.name().to_owned(),
            dkim_domain: auth.dkim_domain.clone(),
            dmarc: auth.dmarc.name().to_owned(),
            dmarc_policy: auth.dmarc_policy.clone(),
            arc: auth.arc.name().to_owned(),
            spam_score: spam.map(|spam| spam.score),
            spam_required_score: spam.map(|spam| spam.required_score),
            spam_reason,
            is_external: false,
        }
    }

    pub fn marked_external(self) -> String {
        json_of(&Self { is_external: true, ..self })
    }

    pub fn of_json(json: Option<&str>) -> Self {
        json.and_then(|json| serde_json::from_str(json).ok()).unwrap_or_default()
    }
}
