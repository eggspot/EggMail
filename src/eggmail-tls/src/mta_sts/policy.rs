use std::error::Error;
use std::fmt;
use std::time::Duration;

use eggmail_core::host_names;

pub const MAX_AGE: Duration = Duration::from_secs(31_557_600);
pub const MAX_POLICY_BYTES: usize = 64 * 1024;
pub const MAX_MX_PATTERNS: usize = 100;

const VERSION: &str = "STSv1";
const MAX_NUMBER_LENGTH: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MtaStsMode {
    None,
    Testing,
    Enforce,
}

impl MtaStsMode {
    fn parse(text: &str) -> Option<Self> {
        [("none", Self::None), ("testing", Self::Testing), ("enforce", Self::Enforce)]
            .into_iter()
            .find_map(|(name, mode)| text.eq_ignore_ascii_case(name).then_some(mode))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct MxPattern(String);

impl MxPattern {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        match text.strip_prefix("*.") {
            Some(parent) => host_names::normalize(parent).map(|parent| Self(format!("*.{parent}"))),
            None => host_names::normalize(text).map(Self),
        }
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    pub fn matches(&self, mx_host: &str) -> bool {
        host_names::normalize(mx_host).is_some_and(|host| self.matches_normalized(&host))
    }

    fn matches_normalized(&self, host: &str) -> bool {
        match self.0.strip_prefix("*.") {
            Some(parent) => host.split_once('.').is_some_and(|(_, rest)| rest == parent),
            None => self.0 == host,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidMtaStsPolicy(&'static str);

impl fmt::Display for InvalidMtaStsPolicy {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl Error for InvalidMtaStsPolicy {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MtaStsPolicy {
    pub mode: MtaStsMode,
    pub mx_patterns: Vec<MxPattern>,
    pub max_age: Duration,
    pub lines: Vec<String>,
}

impl MtaStsPolicy {
    pub fn parse(body: &[u8]) -> Result<Self, InvalidMtaStsPolicy> {
        if body.len() > MAX_POLICY_BYTES {
            return Err(InvalidMtaStsPolicy("policy too large"));
        }

        let text = std::str::from_utf8(body).map_err(|_| InvalidMtaStsPolicy("policy is not valid UTF-8"))?;
        let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
        let mut fields = Fields::default();
        for line in text.split('\n').map(|line| line.trim_end_matches('\r')) {
            if !line.trim().is_empty() {
                fields.add(line)?;
            }
        }

        fields.into_policy()
    }

    pub fn allows(&self, mx_host: &str) -> bool {
        self.mode == MtaStsMode::None
            || host_names::normalize(mx_host)
                .is_some_and(|host| self.mx_patterns.iter().any(|pattern| pattern.matches_normalized(&host)))
    }
}

#[derive(Default)]
struct Fields {
    has_version: bool,
    mode: Option<MtaStsMode>,
    max_age: Option<Duration>,
    mx_patterns: Vec<MxPattern>,
    lines: Vec<String>,
}

impl Fields {
    fn add(&mut self, line: &str) -> Result<(), InvalidMtaStsPolicy> {
        self.lines.push(line.to_owned());
        let blank = [' ', '\t'];
        let (key, value) = line
            .split_once(':')
            .filter(|(key, _)| !key.is_empty())
            .map(|(key, value)| (key.trim_matches(blank), value.trim_matches(blank)))
            .ok_or(InvalidMtaStsPolicy("malformed line"))?;
        match key.to_ascii_lowercase().as_str() {
            "version" if self.has_version || value != VERSION => {
                return Err(InvalidMtaStsPolicy("unsupported or duplicate version"));
            }
            "version" => self.has_version = true,
            "mode" => {
                let mode = MtaStsMode::parse(value).filter(|_| self.mode.is_none());
                self.mode = Some(mode.ok_or(InvalidMtaStsPolicy("invalid or duplicate mode"))?);
            }
            "max_age" => {
                let max_age = parse_max_age(value).filter(|_| self.max_age.is_none());
                self.max_age = Some(max_age.ok_or(InvalidMtaStsPolicy("invalid or duplicate max_age"))?);
            }
            "mx" if self.mx_patterns.len() == MAX_MX_PATTERNS => {
                return Err(InvalidMtaStsPolicy("too many mx lines"));
            }
            "mx" => {
                self.mx_patterns.push(MxPattern::parse(value).ok_or(InvalidMtaStsPolicy("invalid mx pattern"))?);
            }
            _ => {}
        }

        Ok(())
    }

    fn into_policy(self) -> Result<MtaStsPolicy, InvalidMtaStsPolicy> {
        if !self.has_version {
            return Err(InvalidMtaStsPolicy("missing version"));
        }

        let mode = self.mode.ok_or(InvalidMtaStsPolicy("missing mode"))?;
        let max_age = self.max_age.ok_or(InvalidMtaStsPolicy("missing max_age"))?;
        if mode != MtaStsMode::None && self.mx_patterns.is_empty() {
            return Err(InvalidMtaStsPolicy("missing mx"));
        }

        Ok(MtaStsPolicy { mode, mx_patterns: self.mx_patterns, max_age, lines: self.lines })
    }
}

fn parse_max_age(text: &str) -> Option<Duration> {
    let is_number = (1..=MAX_NUMBER_LENGTH).contains(&text.len()) && text.bytes().all(|byte| byte.is_ascii_digit());
    is_number.then(|| text.parse().map_or(MAX_AGE, |seconds| Duration::from_secs(seconds).min(MAX_AGE)))
}
