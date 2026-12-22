use std::fmt::Write as _;
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use eggmail_core::hex;

use super::names;
use crate::settings::domains::{DomainsSettings, ServedMtaStsMode};

pub const PATH: &str = "/.well-known/mta-sts.txt";
pub const HOST_PREFIX: &str = "mta-sts.";
const ID_BYTES: usize = 8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PolicyMode {
    None,
    Testing,
    Enforce,
}

impl PolicyMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Testing => "testing",
            Self::Enforce => "enforce",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtaStsPolicy {
    pub mode: PolicyMode,
    pub mx_hosts: Vec<String>,
    pub max_age: Duration,
}

impl MtaStsPolicy {
    pub fn of_settings(settings: &DomainsSettings, server: Option<&str>) -> Option<Self> {
        let mode = match settings.mta_sts_mode {
            ServedMtaStsMode::Off => return None,
            ServedMtaStsMode::None => PolicyMode::None,
            ServedMtaStsMode::Testing => PolicyMode::Testing,
            ServedMtaStsMode::Enforce => PolicyMode::Enforce,
        };
        let configured: Vec<_> = settings.mta_sts_mx.iter().filter_map(|mx| names::normalize_policy_mx(mx)).collect();
        let mx_hosts =
            if configured.is_empty() { server.map(str::to_owned).into_iter().collect() } else { configured };
        (!mx_hosts.is_empty()).then_some(Self { mode, mx_hosts, max_age: settings.mta_sts_max_age })
    }

    pub fn text(&self) -> String {
        let mut text = format!("version: STSv1\r\nmode: {}\r\n", self.mode.name());
        for host in &self.mx_hosts {
            let _ = write!(text, "mx: {host}\r\n");
        }

        let _ = write!(text, "max_age: {}\r\n", self.max_age.as_secs().max(1));
        text
    }

    pub fn id(&self) -> String {
        hex::encode(&digest(&SHA256, self.text().as_bytes()).as_ref()[..ID_BYTES])
    }
}

pub fn host_of(domain: &str) -> String {
    format!("{HOST_PREFIX}{}", names::lower_case_name(domain))
}

pub fn url_of(domain: &str) -> String {
    format!("https://{}{PATH}", host_of(domain))
}
