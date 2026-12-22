use std::error::Error;
use std::fmt;

use crate::futures::BoxFuture;
use crate::host_names;

const DEFAULT_PORT: u16 = 443;
const MAX_URL_LENGTH: usize = 2048;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct HttpsUrl {
    host: String,
    port: u16,
    path_and_query: String,
}

impl HttpsUrl {
    pub fn new(host: &str, path_and_query: &str) -> Option<Self> {
        Self::parse(&format!("https://{host}{path_and_query}"))
    }

    pub fn parse(text: &str) -> Option<Self> {
        let has_scheme = text.get(..8).is_some_and(|scheme| scheme.eq_ignore_ascii_case("https://"));
        let is_plain = text.len() <= MAX_URL_LENGTH && !text.chars().any(|c| c.is_whitespace() || c.is_control());
        if !has_scheme || !is_plain {
            return None;
        }

        let rest = &text[8..];
        let (authority, path) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
        let (host, port) = match authority.split_once(':') {
            Some((host, "")) => (host, DEFAULT_PORT),
            Some((host, port)) => (host, parse_port(port)?),
            None => (authority, DEFAULT_PORT),
        };
        let host = host_names::normalize(host).filter(|host| host.contains('.'))?;
        if !path.bytes().all(is_url_byte) {
            return None;
        }

        let path_and_query = if path.starts_with('/') { path.to_owned() } else { format!("/{path}") };
        Some(Self { host, port, path_and_query })
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn path_and_query(&self) -> &str {
        &self.path_and_query
    }
}

fn parse_port(port: &str) -> Option<u16> {
    let is_number = port.bytes().all(|byte| byte.is_ascii_digit());
    port.parse().ok().filter(|port| is_number && *port != 0)
}

fn is_url_byte(byte: u8) -> bool {
    byte.is_ascii_graphic() && !b"\"#<>\\^`{|}".contains(&byte)
}

impl fmt::Display for HttpsUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "https://{}", self.host)?;
        if self.port != DEFAULT_PORT {
            write!(f, ":{}", self.port)?;
        }

        f.write_str(&self.path_and_query)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpsMethod {
    Get,
    Post,
}

#[derive(Debug, Clone)]
pub struct HttpsRequest<'a> {
    pub method: HttpsMethod,
    pub url: &'a HttpsUrl,
    pub headers: &'a [(&'a str, &'a str)],
    pub body: &'a [u8],
    pub max_response_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpsResponse {
    pub status: u16,
    pub content_type: Option<String>,
    pub body: ResponseBody,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResponseBody {
    Complete(Vec<u8>),
    TooLarge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpsError {
    Connection,
    NonPublicAddress,
    InvalidCertificate,
    InvalidResponse,
}

impl fmt::Display for HttpsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Connection => "the connection failed",
            Self::NonPublicAddress => "the host has no public address",
            Self::InvalidCertificate => "the server's certificate is not valid for the host",
            Self::InvalidResponse => "the server's answer is not valid HTTP",
        })
    }
}

impl Error for HttpsError {}

/// Sends one HTTPS request to a server chosen by someone outside (a DNS record, a customer's setting).
///
/// An implementation follows no redirect, uses no proxy, sends no cookies, asks for TLS 1.2 or later with a
/// certificate that is valid for the host, and connects to publicly routable addresses only, unless the
/// operator allows others. Dropping the future stops the request.
pub trait HttpsClient: Send + Sync {
    fn send<'a>(&'a self, request: HttpsRequest<'a>) -> BoxFuture<'a, Result<HttpsResponse, HttpsError>>;
}
