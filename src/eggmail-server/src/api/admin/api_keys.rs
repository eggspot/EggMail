use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get};
use eggmail_core::log::LogLevel;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::AdminApiKey;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::api::answers::{self, Answer, optional_time};
use crate::api::authentication::{AdminKeyScopes, Caller};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::text::is_name;
use crate::api::{Api, BASE_PATH, LOG_SOURCE};
use crate::security::api_keys::{self, KeyKind};

const MAX_NAME_CHARS: usize = 80;
const MAX_ACTIVE_KEYS: usize = 100;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewKeyRequest {
    name: Option<String>,
    scopes: Option<Vec<String>>,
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

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new().route("/api-keys", get(list).post(create)).route("/api-keys/{id}", delete(revoke))
}

async fn list(call: Call) -> Answer {
    call.admin().await?;
    let keys = active_keys(&call).await?;
    answers::ok(&keys.into_iter().map(|key| key_answer(key, None)).collect::<Vec<_>>())
}

async fn create(call: Call) -> Answer {
    let admin = call.admin().await?;
    let request = call.read::<NewKeyRequest>().await?;
    let mut errors = FieldErrors::default();
    let name = request.name.as_deref().unwrap_or_default().trim();
    if !is_name(name, MAX_NAME_CHARS) {
        errors.add("name", "A name of 1 to 80 characters is required.");
    }

    let asked = request.scopes.unwrap_or_default();
    let scopes = AdminKeyScopes::of_names(&asked);
    if asked.is_empty() {
        errors.add("scopes", "Select at least one scope.");
    } else if scopes.is_none() {
        errors.add("scopes", format!("Unknown scope. Known: {}.", AdminKeyScopes::all_names().join(", ")));
    }

    errors.check()?;
    if active_keys(&call).await?.len() >= MAX_ACTIVE_KEYS {
        return Err(ApiError::invalid("name", format!("At most {MAX_ACTIVE_KEYS} active admin keys.")));
    }

    let generated = api_keys::generate(KeyKind::Admin);
    let now = call.api.clock.now();
    let key = AdminApiKey {
        id: ids::new_id_at(now),
        name: name.to_owned(),
        prefix: generated.display_prefix,
        key_hash: generated.digest,
        scopes: scopes.unwrap_or_default().to_stored(),
        created_at: now,
        last_used_at: None,
        revoked_at: None,
    };
    call.api.storage.config.add_admin_api_key(&key).await?;
    note(&call.api, "created", &admin, key.id, &format!(" ({}), scopes {}", key.name, key.scopes));
    let location = format!("{BASE_PATH}/admin/api-keys/{}", ids::compact(key.id));
    answers::created(&location, &key_answer(key, Some(generated.token)))
}

async fn revoke(call: Call) -> Answer {
    let admin = call.admin().await?;
    let not_found = || ApiError::not_found("Admin key not found.");
    let id = call.path_id("id").ok_or_else(not_found)?;
    if !call.api.storage.config.revoke_admin_api_key(id, call.api.clock.now()).await? {
        return Err(not_found());
    }

    note(&call.api, "revoked", &admin, id, "");
    answers::no_content()
}

async fn active_keys(call: &Call) -> Result<Vec<AdminApiKey>, ApiError> {
    let mut keys = call.api.storage.config.admin_api_keys().await?;
    keys.retain(|key| key.revoked_at.is_none());
    Ok(keys)
}

fn note(api: &Api, action: &str, actor: &Caller, key_id: Uuid, detail: &str) {
    let message = format!("Admin key {action}: actor {}, key {}{detail}", actor.label(), ids::compact(key_id));
    api.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
}

fn key_answer(key: AdminApiKey, token: Option<String>) -> KeyAnswer {
    KeyAnswer {
        id: ids::compact(key.id),
        name: key.name,
        prefix: key.prefix,
        scopes: AdminKeyScopes::of_stored(&key.scopes).names(),
        created_at: timestamps::iso_milliseconds(key.created_at),
        last_used_at: optional_time(key.last_used_at),
        key: token,
    }
}
