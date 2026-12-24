use eggmail_core::timestamps;
use eggmail_storage::records::MailboxPreference;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::company_policy::ForwardingRule;
use crate::protection::CompanyRules;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AutoReply {
    pub is_on: bool,
    pub starts_at: Option<String>,
    pub ends_at: Option<String>,
    pub subject: String,
    pub text: String,
    pub only_company: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Forwarding {
    pub addresses: Vec<String>,
    pub keeps_copy: bool,
}

impl AutoReply {
    pub fn of(preference: Option<&MailboxPreference>) -> Self {
        preference.and_then(|preference| of_json(preference.auto_reply_json.as_deref())).unwrap_or_default()
    }

    pub fn is_active(&self, now: OffsetDateTime) -> bool {
        let time = |text: &Option<String>| text.as_deref().and_then(|text| OffsetDateTime::parse(text, &Rfc3339).ok());
        self.is_on
            && !self.text.trim().is_empty()
            && time(&self.starts_at).is_none_or(|starts_at| starts_at <= now)
            && time(&self.ends_at).is_none_or(|ends_at| now < ends_at)
    }
}

impl Forwarding {
    pub fn of(preference: Option<&MailboxPreference>) -> Self {
        preference.and_then(|preference| of_json(preference.forward_json.as_deref())).unwrap_or_default()
    }
}

pub fn allowed_targets(rules: &CompanyRules, addresses: impl IntoIterator<Item = String>) -> Vec<String> {
    let is_allowed = |address: &String| match rules.policy.forwarding {
        ForwardingRule::Anywhere => true,
        ForwardingRule::Company => rules.is_own_domain(address),
        ForwardingRule::Nobody => false,
    };
    let mut allowed: Vec<String> = Vec::new();
    for address in addresses.into_iter().map(|address| address.to_lowercase()).filter(is_allowed) {
        if !allowed.contains(&address) {
            allowed.push(address);
        }
    }

    allowed
}

pub fn checked_time(text: &str) -> Option<String> {
    OffsetDateTime::parse(text, &Rfc3339).ok().map(timestamps::iso_milliseconds)
}

fn of_json<T: for<'de> Deserialize<'de>>(json: Option<&str>) -> Option<T> {
    serde_json::from_str(json?).ok()
}
