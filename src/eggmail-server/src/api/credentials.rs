use std::ops::RangeInclusive;
use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get};
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{ApiKey, SmtpCredential};
use serde::{Deserialize, Serialize};

use super::answers::{self, Answer, optional_time};
use super::authentication::Scope;
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::text::is_name;
use super::{Api, BASE_PATH};
use crate::security::api_keys::{self, KeyKind, random_text};
use crate::security::dashboard_accounts::hash_of;

const MAX_KEY_NAME_CHARS: usize = 80;
const SMTP_PASSWORD_BYTES: usize = 18;
const USER_NAME_LENGTHS: RangeInclusive<usize> = 3..=64;
const USER_NAME_EXISTS: &str = "This username already exists.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewKeyRequest {
    name: Option<String>,
    scopes: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewSmtpCredentialRequest {
    username: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeyAnswer {
    id: String,
    name: String,
    prefix: String,
    scopes: Vec<&'static str>,
    created_at: String,
    last_used_at: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    key: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SmtpCredentialAnswer {
    id: String,
    username: String,
    created_at: String,
    enabled: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    password: Option<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/api-keys", get(list_keys).post(create_key))
        .route("/api-keys/{id}", delete(revoke_key))
        .route("/smtp-credentials", get(list_smtp_credentials).post(create_smtp_credential))
        .route("/smtp-credentials/{id}", delete(delete_smtp_credential))
}

async fn list_keys(call: Call) -> Answer {
    let caller = call.tenant(Scope::Keys).await?;
    let keys = call.api.storage.config.api_keys(caller.tenant.id).await?;
    let active = keys.into_iter().filter(|key| key.revoked_at.is_none());
    answers::ok(&active.map(|key| key_answer(key, None)).collect::<Vec<_>>())
}

async fn create_key(call: Call) -> Answer {
    let caller = call.tenant(Scope::Keys).await?;
    let request = call.read::<NewKeyRequest>().await?;
    let mut errors = FieldErrors::default();
    let name = request.name.as_deref().unwrap_or_default().trim();
    if !is_name(name, MAX_KEY_NAME_CHARS) {
        errors.add("name", "A name of 1 to 80 characters is required.");
    }

    let asked = request.scopes.unwrap_or_default();
    let scopes: Option<Vec<_>> = asked.iter().map(|scope| Scope::of_name(scope)).collect();
    match &scopes {
        _ if asked.is_empty() => errors.add("scopes", "Select at least one scope."),
        None => errors.add("scopes", format!("Unknown scope. Known: {}.", Scope::all_names())),
        Some(scopes) if !scopes.iter().all(|scope| caller.caller.has_scope(*scope)) => {
            errors.add("scopes", "An API key can only create keys with scopes it has itself.");
        }
        Some(_) => {}
    }

    errors.check()?;
    let (config, max_keys) = (&call.api.storage.config, call.api.limits().max_api_keys_per_tenant);
    let existing = config.api_keys(caller.tenant.id).await?;
    if existing.iter().filter(|key| key.revoked_at.is_none()).count() >= max_keys {
        return Err(ApiError::invalid("name", format!("At most {max_keys} active API keys per tenant.")));
    }

    let generated = api_keys::generate(KeyKind::Tenant);
    let now = call.api.clock.now();
    let key = ApiKey {
        id: ids::new_id_at(now),
        tenant_id: caller.tenant.id,
        name: name.to_owned(),
        prefix: generated.display_prefix,
        key_hash: generated.digest,
        scopes: Scope::to_stored(&scopes.unwrap_or_default()),
        created_at: now,
        last_used_at: None,
        revoked_at: None,
    };
    config.add_api_key(&key).await?;
    let location = format!("{BASE_PATH}/api-keys/{}", ids::compact(key.id));
    answers::created(&location, &key_answer(key, Some(generated.token)))
}

async fn revoke_key(call: Call) -> Answer {
    let caller = call.tenant(Scope::Keys).await?;
    let not_found = || ApiError::not_found("API key not found.");
    let id = call.path_id("id").ok_or_else(not_found)?;
    let is_revoked = call.api.storage.config.revoke_api_key(caller.tenant.id, id, call.api.clock.now()).await?;
    if is_revoked { answers::no_content() } else { Err(not_found()) }
}

async fn list_smtp_credentials(call: Call) -> Answer {
    let caller = call.tenant(Scope::Keys).await?;
    let credentials = call.api.storage.config.smtp_credentials(caller.tenant.id).await?;
    let to_answer = |credential| smtp_credential_answer(credential, None);
    answers::ok(&credentials.into_iter().map(to_answer).collect::<Vec<_>>())
}

async fn create_smtp_credential(call: Call) -> Answer {
    let caller = call.tenant(Scope::Keys).await?;
    if !caller.caller.has_scope(Scope::Send) {
        return Err(ApiError::forbidden("Creating SMTP credentials needs the 'send' scope as well as 'keys'."));
    }

    let request = call.read::<NewSmtpCredentialRequest>().await?;
    let user_name = request.username.as_deref().unwrap_or_default().trim();
    if !is_user_name(user_name) {
        let problem = "Use 3 to 64 letters, digits, dot, dash, underscore or @.";
        return Err(ApiError::invalid("username", problem));
    }

    let (config, max) = (&call.api.storage.config, call.api.limits().max_smtp_credentials_per_tenant);
    if config.smtp_credentials(caller.tenant.id).await?.len() >= max {
        return Err(ApiError::invalid("username", format!("At most {max} SMTP credentials per tenant.")));
    }

    if config.find_smtp_credential(user_name).await?.is_some() {
        return Err(ApiError::invalid("username", USER_NAME_EXISTS));
    }

    let password = random_text::<SMTP_PASSWORD_BYTES>();
    let now = call.api.clock.now();
    let credential = SmtpCredential {
        id: ids::new_id_at(now),
        tenant_id: caller.tenant.id,
        user_name: user_name.to_owned(),
        password_hash: hash_of(&password).await?,
        enabled: true,
        created_at: now,
    };
    config.upsert_smtp_credential(&credential).await.map_err(|error| {
        if error.is_conflict() { ApiError::invalid("username", USER_NAME_EXISTS) } else { error.into() }
    })?;
    let location = format!("{BASE_PATH}/smtp-credentials/{}", ids::compact(credential.id));
    answers::created(&location, &smtp_credential_answer(credential, Some(password)))
}

async fn delete_smtp_credential(call: Call) -> Answer {
    let caller = call.tenant(Scope::Keys).await?;
    let not_found = || ApiError::not_found("SMTP credential not found.");
    let id = call.path_id("id").ok_or_else(not_found)?;
    let is_deleted = call.api.storage.config.delete_smtp_credential(caller.tenant.id, id).await?;
    if is_deleted { answers::no_content() } else { Err(not_found()) }
}

fn is_user_name(text: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'@' | b'-');
    USER_NAME_LENGTHS.contains(&text.len()) && text.bytes().all(is_allowed)
}

fn key_answer(key: ApiKey, token: Option<String>) -> KeyAnswer {
    KeyAnswer {
        id: ids::compact(key.id),
        name: key.name,
        prefix: key.prefix,
        scopes: Scope::of_stored(&key.scopes).into_iter().map(Scope::name).collect(),
        created_at: timestamps::iso_milliseconds(key.created_at),
        last_used_at: optional_time(key.last_used_at),
        key: token,
    }
}

fn smtp_credential_answer(credential: SmtpCredential, password: Option<String>) -> SmtpCredentialAnswer {
    SmtpCredentialAnswer {
        id: ids::compact(credential.id),
        username: credential.user_name,
        created_at: timestamps::iso_milliseconds(credential.created_at),
        enabled: credential.enabled,
        password,
    }
}
