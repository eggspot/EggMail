#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::net::{IpAddr, Ipv6Addr};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::log::LogLevel;
use eggmail_http_client::{Bytes, HttpClient, HttpRequest, Reach};
use eggmail_storage::records::OAuthClient;
use http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use serde::Deserialize;
use tokio::time::timeout;
use url::{Host, Url};

use crate::api::errors::ApiError;
use crate::api::{Api, LOG_SOURCE};
use crate::inbound::message_content::readable;

pub const LONGEST_NAME: usize = 100;
pub const MAX_REDIRECT_URIS: usize = 10;
const LONGEST_URI: usize = 2000;
const LONGEST_CLIENT_ID: usize = 500;
const DOCUMENT_KEPT_FOR: Duration = Duration::from_hours(1);
const DOCUMENT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_DOCUMENT_BYTES: usize = 16 * 1024;
const NEW_CLIENTS_IN_AN_HOUR: usize = 100;
const MAX_REMEMBERED_ADDRESSES: usize = 100_000;
const HOUR: Duration = Duration::from_hours(1);
const JSON: HeaderValue = HeaderValue::from_static("application/json");
const SCHEMES_THAT_ARE_NOT_APPS: [&str; 17] = [
    "about", "blob", "data", "file", "filesystem", "ftp", "http", "https", "intent", "javascript", "mailto", "sms",
    "tel", "vbscript", "view-source", "ws", "wss",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClientProblem {
    Unknown,
    Unavailable,
}

pub struct ClientDocuments {
    http: HttpClient,
    reach: Reach,
}

#[derive(Deserialize)]
struct ClientDocument {
    client_id: String,
    client_name: Option<String>,
    redirect_uris: Vec<String>,
    token_endpoint_auth_method: Option<String>,
}

impl ClientDocuments {
    pub fn new(http: HttpClient, reach: Reach) -> Self {
        Self { http, reach }
    }

    async fn read(&self, url: &Url) -> Result<OAuthClientParts, String> {
        let request = HttpRequest {
            method: Method::GET,
            url,
            headers: HeaderMap::from_iter([(header::ACCEPT, JSON)]),
            body: Bytes::new(),
            reach: self.reach.clone(),
        };
        let exchange = async {
            let response = self.http.send(request).await?;
            let status = response.status;
            Ok::<_, eggmail_http_client::HttpError>((status, response.body.read(MAX_DOCUMENT_BYTES).await?))
        };
        let answer = timeout(DOCUMENT_TIMEOUT, exchange).await.map_err(|_| "no answer in time".to_owned())?;
        let (status, content) = answer.map_err(|error| error.to_string())?;
        if status != StatusCode::OK || !content.is_complete {
            return Err(format!("it answered {} or more than {MAX_DOCUMENT_BYTES} bytes", status.as_u16()));
        }

        let document: ClientDocument = serde_json::from_slice(&content.bytes).map_err(|error| error.to_string())?;
        if document.client_id != url.as_str() {
            return Err("the document is about another client".to_owned());
        }

        if document.token_endpoint_auth_method.is_some_and(|method| method != "none") {
            return Err("the client wants to authenticate itself, which this server does not support".to_owned());
        }

        OAuthClientParts::of(document.client_name, document.redirect_uris)
            .ok_or_else(|| "the document names no usable return address".to_owned())
    }
}

pub struct OAuthClientParts {
    pub name: String,
    pub redirect_uris: Vec<String>,
}

impl OAuthClientParts {
    pub fn of(name: Option<String>, redirect_uris: Vec<String>) -> Option<Self> {
        let is_usable = (1..=MAX_REDIRECT_URIS).contains(&redirect_uris.len())
            && redirect_uris.iter().all(|uri| is_usable_redirect(uri));
        is_usable.then(|| Self { name: readable(&name.unwrap_or_default(), LONGEST_NAME), redirect_uris })
    }
}

pub async fn client_of(
    api: &Api,
    client_id: &str,
    address: IpAddr,
) -> Result<Result<OAuthClient, ClientProblem>, ApiError> {
    if client_id.len() > LONGEST_CLIENT_ID {
        return Ok(Err(ClientProblem::Unknown));
    }

    let known = api.storage.config.oauth_client(client_id).await?;
    let Some(url) = document_url(client_id) else {
        return Ok(known.ok_or(ClientProblem::Unknown));
    };
    let now = api.clock.now();
    if let Some(client) = known.as_ref().filter(|client| now - client.created_at < DOCUMENT_KEPT_FOR) {
        return Ok(Ok(client.clone()));
    }

    api.new_client_limit.take(address, api.clock.monotonic())?;
    match api.client_documents.read(&url).await {
        Ok(OAuthClientParts { name, redirect_uris }) => {
            let client = OAuthClient { client_id: client_id.to_owned(), name, redirect_uris, created_at: now };
            api.storage.config.upsert_oauth_client(&client).await?;
            Ok(Ok(client))
        }
        Err(problem) => {
            let message = format!("the description of an AI application could not be read from {url}: {problem}");
            api.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
            Ok(known.ok_or(ClientProblem::Unavailable))
        }
    }
}

pub fn document_url(client_id: &str) -> Option<Url> {
    let url = Url::parse(client_id).ok()?;
    let is_plain = url.username().is_empty() && url.password().is_none() && url.fragment().is_none();
    (url.scheme() == "https" && url.path() != "/" && is_plain && url.as_str() == client_id).then_some(url)
}

pub fn is_usable_redirect(uri: &str) -> bool {
    let Some(url) = Url::parse(uri).ok().filter(|_| uri.len() <= LONGEST_URI) else {
        return false;
    };
    let is_plain = url.username().is_empty() && url.password().is_none() && url.fragment().is_none();
    is_plain
        && match url.scheme() {
            "https" => url.host().is_some(),
            "http" => is_on_this_computer(&url),
            scheme => !SCHEMES_THAT_ARE_NOT_APPS.contains(&scheme),
        }
}

pub fn is_same_redirect(registered: &str, asked: &str) -> bool {
    if registered == asked {
        return true;
    }

    let (Ok(registered), Ok(asked)) = (Url::parse(registered), Url::parse(asked)) else {
        return false;
    };
    let without_port = |mut url: Url| url.set_port(None).is_ok().then_some(url);
    let both_are_local = [&registered, &asked].into_iter().all(is_on_this_computer);
    both_are_local && without_port(registered) == without_port(asked)
}

pub fn is_on_this_computer(url: &Url) -> bool {
    url.scheme() == "http"
        && match url.host() {
            Some(Host::Domain(name)) => name == "localhost",
            Some(Host::Ipv4(address)) => address.is_loopback(),
            Some(Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        }
}

#[derive(Default)]
pub struct HourlyLimit(Mutex<Taken>);

#[derive(Default)]
struct Taken {
    since: Duration,
    counts: HashMap<IpAddr, usize>,
}

impl HourlyLimit {
    pub fn take(&self, address: IpAddr, now: Duration) -> Result<(), ApiError> {
        let mut taken = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if now.saturating_sub(taken.since) >= HOUR || taken.counts.len() >= MAX_REMEMBERED_ADDRESSES {
            *taken = Taken { since: now, counts: HashMap::new() };
        }

        let wait = HOUR.saturating_sub(now.saturating_sub(taken.since));
        let count = taken.counts.entry(network_of(address)).or_default();
        if *count >= NEW_CLIENTS_IN_AN_HOUR {
            return Err(ApiError::rate_limited("Too many new applications from this address. Try again later.", wait));
        }

        *count += 1;
        Ok(())
    }
}

fn network_of(address: IpAddr) -> IpAddr {
    match address.to_canonical() {
        IpAddr::V4(address) => IpAddr::V4(address),
        IpAddr::V6(address) => {
            let [a, b, c, d, ..] = address.segments();
            IpAddr::V6(Ipv6Addr::new(a, b, c, d, 0, 0, 0, 0))
        }
    }
}
