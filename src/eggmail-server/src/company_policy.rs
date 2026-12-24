use std::time::Duration;

use eggmail_storage::records::Tenant;
use serde::{Deserialize, Serialize};

use crate::security::dashboard_accounts::SHORTEST_PASSWORD;

const DAY: Duration = Duration::from_hours(24);
pub const PASSWORD_LENGTHS: std::ops::RangeInclusive<usize> = SHORTEST_PASSWORD..=128;
pub const DAYS: std::ops::RangeInclusive<u32> = 1..=36_500;
pub const MOST_FILE_TYPES: usize = 200;
pub const DANGEROUS_FILE_TYPES: [&str; 46] = [
    "ade",
    "adp",
    "apk",
    "appx",
    "appxbundle",
    "bat",
    "cab",
    "chm",
    "cmd",
    "com",
    "cpl",
    "dll",
    "dmg",
    "exe",
    "hta",
    "ins",
    "iso",
    "isp",
    "jar",
    "js",
    "jse",
    "lib",
    "lnk",
    "mde",
    "msc",
    "msi",
    "msix",
    "msixbundle",
    "msp",
    "mst",
    "nsh",
    "pif",
    "ps1",
    "reg",
    "scr",
    "sct",
    "shb",
    "sys",
    "vb",
    "vbe",
    "vbs",
    "vhd",
    "vhdx",
    "wsc",
    "wsf",
    "wsh",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ForwardingRule {
    #[default]
    Anywhere,
    Company,
    Nobody,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DangerousFileRule {
    Deliver,
    #[default]
    Hold,
    Refuse,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompanyPolicy {
    pub requires_second_factor: bool,
    pub only_company_sign_in: bool,
    pub shortest_password: usize,
    pub allows_app_passwords: bool,
    pub creates_mailboxes: bool,
    pub forwarding: ForwardingRule,
    pub dangerous_files: DangerousFileRule,
    pub dangerous_file_types: Vec<String>,
    pub people_release_mail: bool,
    pub marks_external_senders: bool,
    pub keeps_mail_days: Option<u32>,
    pub keeps_discarded_days: Option<u32>,
    pub keeps_audit_days: u32,
}

impl Default for CompanyPolicy {
    fn default() -> Self {
        Self {
            requires_second_factor: false,
            only_company_sign_in: false,
            shortest_password: SHORTEST_PASSWORD,
            allows_app_passwords: true,
            creates_mailboxes: true,
            forwarding: ForwardingRule::default(),
            dangerous_files: DangerousFileRule::default(),
            dangerous_file_types: DANGEROUS_FILE_TYPES.map(str::to_owned).to_vec(),
            people_release_mail: true,
            marks_external_senders: true,
            keeps_mail_days: None,
            keeps_discarded_days: None,
            keeps_audit_days: 400,
        }
    }
}

impl CompanyPolicy {
    pub fn of(tenant: &Tenant) -> Self {
        tenant.policy_json.as_deref().and_then(|json| serde_json::from_str(json).ok()).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }

    pub fn password_problem(&self, password: &str) -> Option<String> {
        let shortest = self.shortest_password;
        (password.chars().count() < shortest)
            .then(|| format!("Your company asks for passwords of at least {shortest} characters."))
    }

    pub fn is_dangerous(&self, file_name: &str) -> bool {
        let extension = file_name.trim_end_matches(['.', ' ']).rsplit_once('.').map(|(_, extension)| extension);
        extension.is_some_and(|extension| {
            self.dangerous_file_types.iter().any(|dangerous| dangerous.eq_ignore_ascii_case(extension))
        })
    }

    pub fn keeps_mail_for(&self) -> Option<Duration> {
        self.keeps_mail_days.map(|days| DAY * days)
    }

    pub fn keeps_discarded_for(&self) -> Option<Duration> {
        self.keeps_discarded_days.map(|days| DAY * days)
    }

    pub fn keeps_audit_for(&self) -> Duration {
        DAY * self.keeps_audit_days
    }
}

#[cfg(test)]
mod tests;
