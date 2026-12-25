use std::sync::Arc;

use aws_lc_rs::hmac::{HMAC_SHA256, Key, sign, verify};
use axum::Router;
use axum::body::Body;
use axum::extract::{Path, State};
use axum::response::Response;
use axum::routing::get;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use bytes::Bytes;
use eggmail_core::EmailAddress;
use eggmail_core::clock::Clock;
use eggmail_core::log::LogLevel;
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_mime::MessageHeaderEditor;
use eggmail_storage::records::{Suppression, SuppressionReason};
use eggmail_storage::stores::config::ConfigStore;
use http::{HeaderValue, StatusCode, header};
use uuid::Uuid;

use super::errors::ApiError;
use super::{Api, LOG_SOURCE};
use crate::error::Result;
use crate::mail_apps::escaped;
use crate::security::auth_throttle::random_key;
use crate::security::server_keys::ServerKey;

pub const KEY_SETTING: &str = "unsubscribe.key";
const LEASE_NAME: &str = "unsubscribe-key";
const PATH: &str = "/unsubscribe/";
const TENANT_BYTES: usize = 16;
const LONGEST_TOKEN: usize = 1000;
const SOURCE: &str = "one-click unsubscribe";

pub struct UnsubscribeLinks {
    key: Key,
    origin: Option<String>,
}

impl UnsubscribeLinks {
    pub async fn load_or_create(
        config: &ConfigStore,
        secrets: &dyn SecretProtector,
        clock: &dyn Clock,
        origin: Option<String>,
    ) -> Result<Self> {
        let key = ServerKey {
            setting: KEY_SETTING,
            lease: LEASE_NAME,
            purpose: SecretPurpose::UnsubscribeKey,
            is_usable: |key| key.len() >= TENANT_BYTES,
            make: random_key,
        };
        Ok(Self::new(&key.load_or_create(config, secrets, clock).await?, origin))
    }

    pub fn new(key: &[u8], origin: Option<String>) -> Self {
        Self { key: Key::new(HMAC_SHA256, key), origin }
    }

    pub fn link_for(&self, tenant_id: Uuid, recipient: &EmailAddress) -> Option<String> {
        let origin = self.origin.as_deref()?;
        let content = [tenant_id.as_bytes().as_slice(), recipient.as_str().as_bytes()].concat();
        let tag = sign(&self.key, &content);
        let (content, tag) = (URL_SAFE_NO_PAD.encode(&content), URL_SAFE_NO_PAD.encode(tag));
        Some(format!("{origin}{PATH}{content}.{tag}"))
    }

    pub fn read(&self, token: &str) -> Option<(Uuid, String)> {
        let (content, tag) = Some(token).filter(|token| token.len() <= LONGEST_TOKEN)?.split_once('.')?;
        let (content, tag) = (URL_SAFE_NO_PAD.decode(content).ok()?, URL_SAFE_NO_PAD.decode(tag).ok()?);
        verify(&self.key, &content, &tag).ok()?;
        let (tenant_id, address) = content.split_at_checked(TENANT_BYTES)?;
        Some((Uuid::from_slice(tenant_id).ok()?, String::from_utf8(address.to_vec()).ok()?))
    }
}

pub fn with_links(
    links: &UnsubscribeLinks,
    tenant_id: Uuid,
    recipients: &[EmailAddress],
    content: &Bytes,
) -> std::result::Result<Bytes, ApiError> {
    let field = "one_click_unsubscribe";
    let [recipient] = recipients else {
        let problem = "Send one message per recipient: the link in it belongs to one person.";
        return Err(ApiError::invalid(field, problem));
    };
    let link = links.link_for(tenant_id, recipient).ok_or_else(|| {
        ApiError::invalid(field, "The server has no public web address (Dashboard:PublicUrl) for the link.")
    })?;
    let mut editor = MessageHeaderEditor::new(content);
    for name in ["List-Unsubscribe", "List-Unsubscribe-Post"] {
        editor.remove(name).map_err(ApiError::failed)?;
    }

    editor
        .prepend("List-Unsubscribe-Post", "List-Unsubscribe=One-Click", true)
        .and_then(|editor| editor.prepend("List-Unsubscribe", &format!("<{link}>"), true))
        .map_err(ApiError::failed)?;
    Ok(editor.to_bytes().into())
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/unsubscribe/{token}", get(show).post(unsubscribe))
}

async fn show(State(api): State<Arc<Api>>, Path(token): Path<String>) -> Response {
    let Some((tenant_id, address)) = api.unsubscribe_links.read(&token) else {
        return page(StatusCode::NOT_FOUND, "Not found", "<p>This link is not valid.</p>");
    };
    let sender = match api.storage.config.tenant(tenant_id).await {
        Ok(Some(tenant)) => tenant.name,
        Ok(None) => return page(StatusCode::NOT_FOUND, "Not found", "<p>This link is not valid.</p>"),
        Err(_) => return try_later(),
    };
    let question = format!(
        "<p>Stop mail from <strong>{}</strong> to <strong>{}</strong>?</p>\
         <form method=\"post\"><button type=\"submit\">Unsubscribe</button></form>",
        escaped(&sender),
        escaped(&address)
    );
    page(StatusCode::OK, "Unsubscribe", &question)
}

async fn unsubscribe(State(api): State<Arc<Api>>, Path(token): Path<String>) -> Response {
    let Some((tenant_id, address)) = api.unsubscribe_links.read(&token) else {
        return page(StatusCode::NOT_FOUND, "Not found", "<p>This link is not valid.</p>");
    };
    let suppression = Suppression {
        tenant_id,
        address,
        reason: SuppressionReason::Unsubscribe,
        source: Some(SOURCE.to_owned()),
        created_at: api.clock.now(),
        message_id: None,
    };
    let config = &api.storage.config;
    let stored = match config.is_suppressed(tenant_id, &suppression.address).await {
        Ok(true) => Ok(()),
        Ok(false) => config.add_suppression(&suppression).await,
        Err(error) => Err(error),
    };
    if let Err(error) = stored {
        api.log.write(LogLevel::Warning, LOG_SOURCE, "somebody could not be unsubscribed", Some(&error));
        return try_later();
    }

    page(StatusCode::OK, "Unsubscribed", "<p>You will get no more of these messages.</p>")
}

fn try_later() -> Response {
    page(StatusCode::SERVICE_UNAVAILABLE, "Try again later", "<p>This did not work. Try again in a few minutes.</p>")
}

fn page(status: StatusCode, title: &str, content: &str) -> Response {
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"robots\" content=\"noindex\">\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><title>{title}</title></head>\
         <body><h1>{title}</h1>{content}</body></html>"
    );
    let mut response = Response::new(Body::from(html));
    *response.status_mut() = status;
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

#[cfg(test)]
mod tests;
