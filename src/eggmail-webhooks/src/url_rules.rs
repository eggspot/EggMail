use std::error::Error;
use std::fmt;
use std::net::IpAddr;

use eggmail_core::IpNetwork;
use eggmail_core::network_addresses::is_publicly_routable;
use url::{Host, Url};

const MAX_LENGTH: usize = 2048;

#[derive(Debug, Clone, Copy, Default)]
pub struct WebhookUrlRules<'a> {
    pub allow_http: bool,
    pub allowed_networks: &'a [IpNetwork],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WebhookUrlError {
    NotAbsolute,
    ForbiddenCharacter,
    OnlyHttps,
    OnlyHttpAndHttps,
    Credentials,
    HostNotAllowed,
    NonPublicAddress,
}

impl fmt::Display for WebhookUrlError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::NotAbsolute => "The URL is not a valid absolute URL.",
            Self::ForbiddenCharacter => "The URL must not contain spaces, backslashes or control characters.",
            Self::OnlyHttps => "Only https URLs are allowed.",
            Self::OnlyHttpAndHttps => "Only http and https URLs are supported.",
            Self::Credentials => "Credentials in the URL are not allowed.",
            Self::HostNotAllowed => "The host is not allowed.",
            Self::NonPublicAddress => "The address is in a non-public range.",
        })
    }
}

impl Error for WebhookUrlError {}

impl WebhookUrlRules<'_> {
    pub fn check(&self, text: &str) -> Result<Url, WebhookUrlError> {
        let text = text.trim();
        if text.is_empty() || text.chars().count() > MAX_LENGTH {
            return Err(WebhookUrlError::NotAbsolute);
        }

        if text.chars().any(is_forbidden) {
            return Err(WebhookUrlError::ForbiddenCharacter);
        }

        let url = Url::parse(text).map_err(|_| WebhookUrlError::NotAbsolute)?;
        match url.scheme() {
            "https" => {}
            "http" if self.allow_http => {}
            _ if self.allow_http => return Err(WebhookUrlError::OnlyHttpAndHttps),
            _ => return Err(WebhookUrlError::OnlyHttps),
        }

        let authority = text.split(['/', '?', '#']).nth(2).unwrap_or_default();
        if authority.contains('@') || !url.username().is_empty() || url.password().is_some() {
            return Err(WebhookUrlError::Credentials);
        }

        match url.host() {
            Some(Host::Domain(name)) => self.check_name(name)?,
            Some(Host::Ipv4(address)) => self.check_address(IpAddr::V4(address))?,
            Some(Host::Ipv6(address)) => self.check_address(IpAddr::V6(address))?,
            None => return Err(WebhookUrlError::HostNotAllowed),
        }

        Ok(url)
    }

    fn check_name(&self, name: &str) -> Result<(), WebhookUrlError> {
        let name = name.trim_end_matches('.');
        let is_this_machine = name == "localhost" || name.ends_with(".localhost");
        if name.is_empty() || (is_this_machine && self.allowed_networks.is_empty()) {
            return Err(WebhookUrlError::HostNotAllowed);
        }

        Ok(())
    }

    fn check_address(&self, address: IpAddr) -> Result<(), WebhookUrlError> {
        let is_allowed = is_publicly_routable(address)
            || self.allowed_networks.iter().any(|network| network.contains(address));
        is_allowed.then_some(()).ok_or(WebhookUrlError::NonPublicAddress)
    }
}

fn is_forbidden(c: char) -> bool {
    c == '\\'
        || c.is_whitespace()
        || c.is_control()
        || matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}
