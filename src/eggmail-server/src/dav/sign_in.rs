use axum::body::Body;
use axum::response::Response;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use http::request::Parts;
use http::{HeaderValue, StatusCode, header};
use uuid::Uuid;

use super::DavFailure;
use crate::api::Api;
use crate::api::call::ClientConnection;
use crate::error::ServerError;
use crate::security::app_passwords::AppPasswords;
use crate::security::auth_throttle::mail_account_key;

const ASK: HeaderValue = HeaderValue::from_static("Basic realm=\"EggMail\", charset=\"UTF-8\"");

#[derive(Debug, Clone)]
pub struct DavPerson {
    pub user_id: Uuid,
    pub tenant_id: Uuid,
    pub company: String,
    pub address: String,
    pub name: String,
}

pub async fn sign_in(api: &Api, parts: &Parts) -> Result<DavPerson, DavFailure> {
    let client = parts.extensions.get::<ClientConnection>();
    let client = client.ok_or_else(|| ServerError::new("the request names no client connection"))?;
    let (user_name, password) = credentials_in(parts).ok_or_else(ask)?;
    let key = mail_account_key(client.address, &user_name);
    let check = api.throttle.check(&[&key]).await;
    if check.is_locked_out() {
        return Err(answer(StatusCode::TOO_MANY_REQUESTS).into());
    }

    let app_passwords = AppPasswords::new(api.storage.config.clone(), std::sync::Arc::clone(&api.clock));
    let Some(account) = app_passwords.account_of(&user_name, &password).await? else {
        api.throttle.record_failure(&[&key]).await;
        return Err(ask().into());
    };
    api.throttle.record_success(&check, &[&key]).await;
    Ok(DavPerson {
        user_id: account.user_id,
        tenant_id: account.tenant.id,
        company: account.tenant.name,
        name: Some(account.mailbox.display_name)
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| account.mailbox.address.clone()),
        address: account.mailbox.address,
    })
}

fn credentials_in(parts: &Parts) -> Option<(String, String)> {
    let written = parts.headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, encoded) = written.split_once(' ')?;
    if !scheme.eq_ignore_ascii_case("Basic") {
        return None;
    }

    let decoded = String::from_utf8(STANDARD.decode(encoded.trim()).ok()?).ok()?;
    let (user_name, password) = decoded.split_once(':')?;
    Some((user_name.to_owned(), password.to_owned()))
}

fn ask() -> Response {
    let mut response = answer(StatusCode::UNAUTHORIZED);
    response.headers_mut().insert(header::WWW_AUTHENTICATE, ASK);
    response
}

fn answer(status: StatusCode) -> Response {
    let mut response = Response::new(Body::empty());
    *response.status_mut() = status;
    response
}
