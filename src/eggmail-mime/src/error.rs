use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderInjection {
    pub header_name: String,
    pub reason: &'static str,
}

impl HeaderInjection {
    pub(crate) fn new(header_name: &str, reason: &'static str) -> Self {
        Self { header_name: header_name.to_owned(), reason }
    }
}

impl fmt::Display for HeaderInjection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const MAX_SHOWN: usize = 64;
        let mut chars = self.header_name.chars();
        let shown: String = chars.by_ref().take(MAX_SHOWN).map(|c| if c.is_control() { '?' } else { c }).collect();
        let more = if chars.next().is_some() { "..." } else { "" };
        write!(f, "Rejected header '{shown}{more}': {}", self.reason)
    }
}

impl Error for HeaderInjection {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MimeError {
    HeaderInjection(HeaderInjection),
    CannotBuild(String),
}

impl MimeError {
    pub(crate) fn cannot_build(message: impl Into<String>) -> Self {
        Self::CannotBuild(message.into())
    }
}

impl From<HeaderInjection> for MimeError {
    fn from(error: HeaderInjection) -> Self {
        Self::HeaderInjection(error)
    }
}

impl fmt::Display for MimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::HeaderInjection(error) => error.fmt(f),
            Self::CannotBuild(message) => f.write_str(message),
        }
    }
}

impl Error for MimeError {}
