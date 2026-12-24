use std::ops::RangeInclusive;
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::rand;
use axum::Router;
use axum::body::Body;
use axum::response::Response;
use axum::routing::{get, post, put};
use eggmail_core::log::LogLevel;
use eggmail_core::{hex, ids, timestamps};
use eggmail_gateway::links::{HandlingReport, HeldAddresses, LinkDetails, LinkRequest, LinkRequested, WantedAddresses};
use eggmail_storage::records::{GatewayLink, GatewayLinkRequest};
use http::{HeaderValue, header};
use serde::Serialize;

use super::answers::{self, Answer};
use super::authentication::bearer_token;
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::mailboxes::split_address;
use super::text::is_name;
use super::{Api, BASE_PATH, LOG_SOURCE};
use crate::error::ServerError;
use crate::gateway::{Gateway, LinkedServer, Settled};
use crate::security::api_keys::{self, KeyKind};
use crate::settings::mail_clients::MailServers;

pub const APPROVAL_PAGE: &str = "/mail/connect-server";
const REQUEST_LASTS: Duration = Duration::from_mins(10);
const LONGEST_NAME: usize = 100;
const MAX_ADDRESSES: usize = 1000;
const LONGEST_WAIT_SECONDS: usize = 50;
const LETTERS_OF_CODES: &[u8; 20] = b"BCDFGHJKLMNPQRSTVWXZ";
const HALF_CODE_LENGTH: usize = 4;
const CODE_LENGTH: usize = 2 * HALF_CODE_LENGTH;
const FAIR_BYTES: RangeInclusive<u8> = 0..=239;
const BINARY: HeaderValue = HeaderValue::from_static("application/octet-stream");
const UNKNOWN_SECRET: &str = "This server is not linked here, or its link was ended.";

#[derive(Serialize)]
struct WaitingAnswer {
    status: &'static str,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/gateway/link-requests", post(ask_for_link))
        .route("/gateway/link", get(show_link).delete(end_link))
        .route("/gateway/link/addresses", put(set_addresses))
        .route("/gateway/mail", get(next_mail))
        .route("/gateway/mail/{messageId}/outcome", post(settle))
}

pub(crate) fn opened(api: &Api) -> Result<&Gateway, ApiError> {
    let gateway = &api.gateway;
    if gateway.is_enabled() { Ok(gateway) } else { Err(ApiError::not_found("This server is not a gateway.")) }
}

async fn ask_for_link(call: Call) -> Answer {
    opened(&call.api)?;
    call.api.link_request_limit.take(call.client.address, call.api.clock.monotonic())?;
    let request = call.read::<LinkRequest>().await?;
    let mut errors = FieldErrors::default();
    let name = request.name.trim();
    if !is_name(name, LONGEST_NAME) {
        errors.add("name", format!("Name the server: 1 to {LONGEST_NAME} characters."));
    }

    let digest = hex::decode::<32>(&request.secret_digest);
    if digest.is_none() {
        errors.add("secretDigest", "The SHA-256 digest of the secret is required, as 64 hexadecimal digits.");
    }

    errors.check()?;
    let origin = call.api.settings().dashboard.public_origin();
    let origin = origin.ok_or_else(|| ApiError::failed(ServerError::new("Dashboard:PublicUrl is not set")))?;
    let now = call.api.clock.now();
    let asked = GatewayLinkRequest {
        secret_hash: digest.unwrap_or_default().to_vec(),
        code: new_code(),
        name: name.to_owned(),
        asked_from: call.client.address.to_canonical().to_string(),
        created_at: now,
        expires_at: now + REQUEST_LASTS,
    };
    let config = &call.api.storage.config;
    if config.find_gateway_link(&asked.secret_hash).await?.is_some() {
        return Err(already_asked());
    }

    match config.add_gateway_link_request(&asked).await {
        Err(error) if error.is_conflict() => return Err(already_asked()),
        added => added?,
    }

    answers::created(
        &format!("{BASE_PATH}/gateway/link"),
        &LinkRequested {
            approval_url: format!("{origin}{APPROVAL_PAGE}?code={}", asked.code),
            code: asked.code,
            expires_at: timestamps::iso_milliseconds(asked.expires_at),
        },
    )
}

async fn show_link(call: Call) -> Answer {
    let gateway = opened(&call.api)?;
    let secret = secret_of(&call)?;
    if let Some(LinkedServer { link, .. }) = gateway.sign_in(secret).await? {
        gateway.note_connection(&link).await?;
        return answers::ok(&details_of(&call.api, link).await?);
    }

    let digest = api_keys::digest_of(secret);
    match call.api.storage.config.find_gateway_link_request(&digest, call.api.clock.now()).await? {
        Some(_) => answers::accepted(&WaitingAnswer { status: "waiting" }),
        None => Err(ApiError::unauthorized(UNKNOWN_SECRET)),
    }
}

async fn end_link(call: Call) -> Answer {
    let LinkedServer { link, .. } = linked_server(&call).await?;
    remove_link(&call.api, &link, "the server itself").await?;
    answers::no_content()
}

async fn set_addresses(call: Call) -> Answer {
    let LinkedServer { link, .. } = linked_server(&call).await?;
    let wanted = call.read::<WantedAddresses>().await?.addresses;
    if link.is_shared {
        let detail = "A server on the shared domain keeps the one address it was given.";
        return Err(ApiError::conflict(detail).reason("shared_domain"));
    }

    if wanted.len() > MAX_ADDRESSES {
        return Err(ApiError::invalid("addresses", format!("At most {MAX_ADDRESSES} addresses.")));
    }

    let domain = domain_of(&call.api, &link).await?;
    let (mut errors, mut addresses) = (FieldErrors::default(), Vec::with_capacity(wanted.len()));
    for (index, address) in wanted.iter().enumerate() {
        match split_address(address).filter(|(_, of_domain)| *of_domain == domain) {
            Some((local_part, _)) => addresses.push(format!("{local_part}@{domain}")),
            None => errors.add(format!("addresses[{index}]"), format!("Must be an address of {domain}.")),
        }
    }

    errors.check()?;
    let config = &call.api.storage.config;
    let taken = config.replace_gateway_addresses(&link, &addresses, call.api.clock.now()).await?;
    note_changed_addresses(&call.api);
    answers::ok(&HeldAddresses { addresses: addresses_of(&call.api, &link).await?, taken })
}

async fn next_mail(call: Call) -> Answer {
    let LinkedServer { link, .. } = linked_server(&call).await?;
    let mut query = call.query();
    let wait = query.number("wait", 0, 0, LONGEST_WAIT_SECONDS);
    query.check()?;
    if !call.api.mail_gate.is_open() {
        return Err(ApiError::not_ready("The server is moving its data. Ask again shortly."));
    }

    let gateway = &call.api.gateway;
    gateway.note_connection(&link).await?;
    match gateway.next_mail(&link, Duration::from_secs(wait as u64)).await? {
        Some(mail) => {
            let mut response = Response::new(Body::from(mail));
            response.headers_mut().insert(header::CONTENT_TYPE, BINARY);
            Ok(response)
        }
        None => answers::no_content(),
    }
}

async fn settle(call: Call) -> Answer {
    let server = linked_server(&call).await?;
    let unknown = || ApiError::not_found("Message not found.");
    let message_id = call.path_id("messageId").ok_or_else(unknown)?;
    let report = call.read::<HandlingReport>().await?;
    match call.api.gateway.settle(&server, message_id, &report).await? {
        Settled::Taken => answers::no_content(),
        Settled::Unknown => Err(unknown()),
        Settled::HandedOutAgain => {
            let detail = "The message was not fetched by this server, or it is handed out again.";
            Err(ApiError::conflict(detail).reason("not_fetched"))
        }
    }
}

async fn linked_server(call: &Call) -> Result<LinkedServer, ApiError> {
    let gateway = opened(&call.api)?;
    gateway.sign_in(secret_of(call)?).await?.ok_or_else(|| ApiError::unauthorized(UNKNOWN_SECRET))
}

fn secret_of(call: &Call) -> Result<&str, ApiError> {
    let authorization = call.headers().get(header::AUTHORIZATION).and_then(|value| value.to_str().ok());
    let secret = bearer_token(authorization.unwrap_or_default())?;
    if KeyKind::of_token(secret) == Some(KeyKind::LinkedServer) {
        Ok(secret)
    } else {
        Err(ApiError::unauthorized("Only the secret of a linked server opens this endpoint."))
    }
}

async fn details_of(api: &Api, link: GatewayLink) -> Result<LinkDetails, ApiError> {
    let servers = MailServers::of_settings(api.settings());
    let servers = servers.ok_or_else(|| ApiError::failed(ServerError::new("the server has no usable host name")))?;
    Ok(LinkDetails {
        id: link.id,
        domain: domain_of(api, &link).await?,
        is_shared: link.is_shared,
        addresses: addresses_of(api, &link).await?,
        name: link.name,
        submission_host: servers.host,
        submission_port: servers.submission_port,
    })
}

async fn domain_of(api: &Api, link: &GatewayLink) -> Result<String, ApiError> {
    let domain = api.storage.config.domain(link.domain_id).await?;
    Ok(domain.ok_or_else(|| ApiError::unauthorized(UNKNOWN_SECRET))?.name)
}

async fn addresses_of(api: &Api, link: &GatewayLink) -> Result<Vec<String>, ApiError> {
    let addresses = api.storage.config.gateway_addresses(Some(link.id)).await?;
    Ok(addresses.into_iter().map(|address| address.address).collect())
}

pub(crate) async fn remove_link(api: &Api, link: &GatewayLink, actor: &str) -> Result<bool, ApiError> {
    if !api.storage.config.delete_gateway_link(link.id).await? {
        return Ok(false);
    }

    api.gateway.forget(link.id);
    note_changed_addresses(api);
    let message = format!("Linked server removed: actor {actor}, server {} ({})", ids::compact(link.id), link.name);
    api.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
    Ok(true)
}

pub(crate) fn note_changed_addresses(api: &Api) {
    api.inbound_changes.note();
    api.verification.registrar().changes.note();
}

pub(crate) fn code_in(text: &str) -> Option<String> {
    let letters: String = text.chars().filter(|character| !matches!(character, '-' | ' ')).collect();
    let letters = letters.to_ascii_uppercase();
    let is_code = letters.len() == CODE_LENGTH && letters.bytes().all(|letter| LETTERS_OF_CODES.contains(&letter));
    is_code.then(|| shown_code(&letters))
}

fn new_code() -> String {
    let mut letters = String::with_capacity(CODE_LENGTH);
    let mut bytes = [0; 4 * CODE_LENGTH];
    while letters.len() < CODE_LENGTH {
        rand::fill(&mut bytes).expect("the operating system provides random bytes");
        let fair = bytes.iter().filter(|byte| FAIR_BYTES.contains(byte));
        let drawn = fair.map(|byte| char::from(LETTERS_OF_CODES[usize::from(*byte) % LETTERS_OF_CODES.len()]));
        letters.extend(drawn.take(CODE_LENGTH - letters.len()));
    }

    shown_code(&letters)
}

fn shown_code(letters: &str) -> String {
    let (first, second) = letters.split_at(HALF_CODE_LENGTH);
    format!("{first}-{second}")
}

fn already_asked() -> ApiError {
    ApiError::conflict("This secret is in use already. Ask again with a new one.").reason("secret_in_use")
}

#[cfg(test)]
mod tests;
