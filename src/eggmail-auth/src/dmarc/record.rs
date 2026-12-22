use std::error::Error;
use std::fmt;

use crate::dmarc::report_uri::ReportUri;

pub const MAX_RECORD_LENGTH: usize = 4096;
pub const MAX_REPORT_URIS: usize = 32;
const VERSION: &str = "DMARC1";
const MAX_TAGS: usize = 64;
const MAX_FORMAT_LENGTH: usize = 32;
const MAX_INTERVAL_DIGITS: usize = 18;
const DAY_IN_SECONDS: u64 = 86_400;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub enum DmarcPolicy {
    #[default]
    None,
    Quarantine,
    Reject,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AlignmentMode {
    #[default]
    Relaxed,
    Strict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DmarcRecord {
    pub text: String,
    pub policy: DmarcPolicy,
    pub subdomain_policy: Option<DmarcPolicy>,
    pub dkim_alignment: AlignmentMode,
    pub spf_alignment: AlignmentMode,
    pub percentage: u8,
    pub aggregate_report_uris: Vec<ReportUri>,
    pub failure_report_uris: Vec<ReportUri>,
    pub failure_options: String,
    pub failure_report_format: String,
    pub report_interval_seconds: u64,
    pub is_monitoring_fallback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InvalidDmarcRecord {
    MissingVersion,
    TooLong,
    TooManyTags,
    InvalidPolicy,
    InvalidSubdomainPolicy,
}

struct Tags<'a>(Vec<(String, &'a str)>);

impl DmarcPolicy {
    pub fn parse(name: &str) -> Option<Self> {
        [Self::None, Self::Quarantine, Self::Reject]
            .into_iter()
            .find(|policy| policy.name().eq_ignore_ascii_case(name))
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Quarantine => "quarantine",
            Self::Reject => "reject",
        }
    }

    pub fn next_lower(self) -> Self {
        match self {
            Self::Reject => Self::Quarantine,
            Self::Quarantine | Self::None => Self::None,
        }
    }
}

impl AlignmentMode {
    pub fn parse(tag: &str) -> Self {
        if tag.eq_ignore_ascii_case("s") { Self::Strict } else { Self::Relaxed }
    }

    pub fn tag(self) -> &'static str {
        match self {
            Self::Relaxed => "r",
            Self::Strict => "s",
        }
    }
}

pub fn is_dmarc_record(text: &str) -> bool {
    let Some((name, value)) = text.split_once('=') else {
        return false;
    };
    let value = value.trim_start();
    let version = value.get(..VERSION.len());
    name.trim().eq_ignore_ascii_case("v")
        && version.is_some_and(|version| version.eq_ignore_ascii_case(VERSION))
        && value[VERSION.len()..].chars().next().is_none_or(|next| next == ';' || next.is_whitespace())
}

impl DmarcRecord {
    pub fn parse(text: &str) -> Result<Self, InvalidDmarcRecord> {
        if !is_dmarc_record(text) {
            return Err(InvalidDmarcRecord::MissingVersion);
        }

        if text.len() > MAX_RECORD_LENGTH {
            return Err(InvalidDmarcRecord::TooLong);
        }

        let tags = Tags::parse(text)?;
        let aggregate_report_uris = tags.report_uris("rua");
        let policies = tags.policies();
        if let (Err(error), true) = (policies, aggregate_report_uris.is_empty()) {
            return Err(error);
        }

        let (policy, subdomain_policy) = policies.unwrap_or_default();
        Ok(Self {
            text: text.to_owned(),
            policy,
            subdomain_policy,
            dkim_alignment: tags.alignment("adkim"),
            spf_alignment: tags.alignment("aspf"),
            percentage: tags.percentage(),
            aggregate_report_uris,
            failure_report_uris: tags.report_uris("ruf"),
            failure_options: tags.failure_options(),
            failure_report_format: tags.failure_report_format(),
            report_interval_seconds: tags.report_interval_seconds(),
            is_monitoring_fallback: policies.is_err(),
        })
    }

    pub fn policy_for_subdomains(&self) -> DmarcPolicy {
        self.subdomain_policy.unwrap_or(self.policy)
    }
}

impl<'a> Tags<'a> {
    fn parse(text: &'a str) -> Result<Self, InvalidDmarcRecord> {
        let mut tags: Vec<(String, &'a str)> = Vec::new();
        for (name, value) in text.split(';').filter_map(|tag| tag.split_once('=')) {
            let name = name.trim().to_ascii_lowercase();
            if name.is_empty() || tags.iter().any(|(known, _)| *known == name) {
                continue;
            }

            if tags.len() == MAX_TAGS {
                return Err(InvalidDmarcRecord::TooManyTags);
            }

            tags.push((name, value.trim()));
        }

        Ok(Self(tags))
    }

    fn value(&self, name: &str) -> Option<&'a str> {
        self.0.iter().find(|(known, _)| known == name).map(|(_, value)| *value)
    }

    fn policies(&self) -> Result<(DmarcPolicy, Option<DmarcPolicy>), InvalidDmarcRecord> {
        let policy = self.value("p").and_then(DmarcPolicy::parse).ok_or(InvalidDmarcRecord::InvalidPolicy)?;
        let subdomain_policy = match self.value("sp") {
            Some(name) => Some(DmarcPolicy::parse(name).ok_or(InvalidDmarcRecord::InvalidSubdomainPolicy)?),
            None => None,
        };
        Ok((policy, subdomain_policy))
    }

    fn alignment(&self, name: &str) -> AlignmentMode {
        self.value(name).map(AlignmentMode::parse).unwrap_or_default()
    }

    fn percentage(&self) -> u8 {
        self.value("pct")
            .filter(|value| is_number(value))
            .and_then(|value| value.parse().ok())
            .filter(|percentage| *percentage <= 100)
            .unwrap_or(100)
    }

    fn report_interval_seconds(&self) -> u64 {
        self.value("ri")
            .filter(|value| is_number(value) && value.len() <= MAX_INTERVAL_DIGITS)
            .and_then(|value| value.parse().ok())
            .filter(|seconds| *seconds > 0)
            .unwrap_or(DAY_IN_SECONDS)
    }

    fn failure_options(&self) -> String {
        let mut kept: Vec<String> = Vec::new();
        for option in self.value("fo").unwrap_or_default().split(':').map(|option| option.trim().to_ascii_lowercase()) {
            if matches!(option.as_str(), "0" | "1" | "d" | "s") && !kept.contains(&option) {
                kept.push(option);
            }
        }

        if kept.is_empty() { "0".to_owned() } else { kept.join(":") }
    }

    fn failure_report_format(&self) -> String {
        self.value("rf")
            .filter(|format| (1..=MAX_FORMAT_LENGTH).contains(&format.len()))
            .unwrap_or("afrf")
            .to_ascii_lowercase()
    }

    fn report_uris(&self, name: &str) -> Vec<ReportUri> {
        self.value(name).unwrap_or_default().split(',').filter_map(ReportUri::parse).take(MAX_REPORT_URIS).collect()
    }
}

fn is_number(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

impl fmt::Display for InvalidDmarcRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::MissingVersion => "missing v=DMARC1",
            Self::TooLong => "DMARC record too long",
            Self::TooManyTags => "too many tags",
            Self::InvalidPolicy => "missing or invalid p tag",
            Self::InvalidSubdomainPolicy => "invalid sp tag",
        })
    }
}

impl Error for InvalidDmarcRecord {}
