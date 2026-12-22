use std::error::Error;
use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DnsFailure {
    Unspecified,
    Timeout,
    Network,
    MalformedResponse,
    ResponseMismatch,
    ResolutionLimit,
    InvalidRequest,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsError {
    pub failure: DnsFailure,
    message: String,
}

impl DnsError {
    pub fn new(failure: DnsFailure, message: impl Into<String>) -> Self {
        Self { failure, message: message.into() }
    }

    pub(crate) fn malformed(detail: &str) -> Self {
        Self::new(DnsFailure::MalformedResponse, format!("Malformed DNS response: {detail}."))
    }

    pub(crate) fn mismatch(message: impl Into<String>) -> Self {
        Self::new(DnsFailure::ResponseMismatch, message)
    }
}

impl fmt::Display for DnsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for DnsError {}
