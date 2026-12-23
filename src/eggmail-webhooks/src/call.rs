use std::fmt;
use std::time::Duration;

use bytes::Bytes;
use eggmail_http_client::{HeaderMap, HeaderValue, HttpError, StatusCode};
use eggmail_storage::records::WebhookEndpoint;
use time::OffsetDateTime;

use crate::signature::SigningSecret;

#[derive(Debug, Clone, Copy)]
pub enum CallTarget<'a> {
    Tenant(&'a WebhookEndpoint),
    Platform(&'a str),
}

pub struct WebhookCall<'a> {
    pub target: CallTarget<'a>,
    pub webhook_id: &'a str,
    pub payload: Bytes,
    pub content_type: HeaderValue,
    pub extra_headers: HeaderMap,
    pub secrets: &'a [SigningSecret],
    pub at: OffsetDateTime,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallResult {
    pub status: Option<u16>,
    pub failure: Option<CallFailure>,
    pub response_snippet: Option<String>,
    pub duration: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CallFailure {
    Timeout,
    ConnectFailed,
    AddressRefused,
    Throttled,
    Gone,
    RedirectNotFollowed,
    Status(u16),
    Broken,
    EndpointUnavailable,
    SecretUnreadable,
}

impl CallFailure {
    pub fn of_status(status: StatusCode) -> Option<Self> {
        match status.as_u16() {
            200..=299 => None,
            300..=399 => Some(Self::RedirectNotFollowed),
            410 => Some(Self::Gone),
            429 | 502 | 504 => Some(Self::Throttled),
            status => Some(Self::Status(status)),
        }
    }

    pub fn metric_reason(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::ConnectFailed => "connect_failed",
            Self::AddressRefused => "ssrf_blocked",
            Self::Throttled => "throttled",
            Self::Gone => "gone",
            Self::RedirectNotFollowed => "redirect",
            Self::Status(400..=499) => "http_4xx",
            Self::Status(500..=599) => "http_5xx",
            Self::Status(_) | Self::Broken => "other",
            Self::EndpointUnavailable => "endpoint_unavailable",
            Self::SecretUnreadable => "secret_unreadable",
        }
    }
}

impl fmt::Display for CallFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::RedirectNotFollowed => f.write_str("redirect_not_followed"),
            Self::Status(status) => write!(f, "http_{status}"),
            Self::Broken => f.write_str("http_error"),
            _ => f.write_str(self.metric_reason()),
        }
    }
}

impl From<&HttpError> for CallFailure {
    fn from(error: &HttpError) -> Self {
        match error {
            _ if error.is_timeout() => Self::Timeout,
            HttpError::AddressRefused => Self::AddressRefused,
            HttpError::ConnectFailed(_) => Self::ConnectFailed,
            _ => Self::Broken,
        }
    }
}
