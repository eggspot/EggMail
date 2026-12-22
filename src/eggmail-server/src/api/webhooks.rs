use std::collections::BTreeSet;
use std::sync::Arc;

use axum::Router;
use axum::routing::{delete, get, post};
use eggmail_core::secrets::SecretPurpose;
use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{WebhookAttempt, WebhookEndpoint, WebhookEventDraft};
use eggmail_webhooks::{SigningSecret, WebhookUrlRules, events};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::answers::{self, Answer, optional_time};
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::errors::{ApiError, FieldErrors};
use super::{Api, BASE_PATH};

pub const TEST_EVENT_TYPE: &str = "webhook.test";
const EVERY_EVENT_TYPE: &str = "*";
const MAX_EVENT_TYPES: usize = 32;
const DISABLED_BY_OWNER: &str = "Disabled by the account owner.";
const USED_BY_ROUTES: &str =
    "The endpoint is the target of inbound routes: change or delete those routes first.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct NewEndpointRequest {
    url: Option<String>,
    event_types: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndpointChangeRequest {
    url: Option<String>,
    event_types: Option<Vec<String>>,
    enabled: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EndpointAnswer {
    id: String,
    url: String,
    #[serde(rename = "event_types")]
    event_types: Vec<String>,
    enabled: bool,
    disabled_reason: Option<String>,
    disabled_at: Option<String>,
    created_at: String,
    secret_rotation_pending: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AttemptAnswer {
    id: String,
    outbox_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    event_type: Option<String>,
    at: String,
    status: Option<u16>,
    duration_ms: u64,
    error_class: Option<String>,
    snippet: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QueuedEventAnswer {
    outbox_id: String,
    status: &'static str,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/webhooks", get(list).post(create))
        .route("/webhooks/{id}", get(show).patch(change).delete(remove))
        .route("/webhooks/{id}/rotate-secret", post(rotate_secret))
        .route("/webhooks/{id}/previous-secret", delete(remove_previous_secret))
        .route("/webhooks/{id}/test", post(send_test))
        .route("/webhooks/{id}/attempts", get(attempts))
        .route("/webhook-events/{id}/replay", post(replay))
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let endpoints = call.api.storage.config.webhook_endpoints(Some(caller.tenant.id)).await?;
    let to_answer = |endpoint| endpoint_answer(&call.api, endpoint, None);
    answers::ok(&endpoints.into_iter().map(to_answer).collect::<Vec<_>>())
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    answers::ok(&endpoint_answer(&call.api, find(&call, &caller).await?, None))
}

async fn create(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let NewEndpointRequest { url, event_types } = call.read().await?;
    let url = url.unwrap_or_default().trim().to_owned();
    let event_types = distinct(event_types.unwrap_or_default());
    let mut errors = FieldErrors::default();
    check_url(&call.api, caller.tenant.id, &url, &mut errors).await?;
    check_event_types(&event_types, &mut errors);
    errors.check()?;
    let (config, max_endpoints) = (&call.api.storage.config, call.api.limits().max_webhooks_per_tenant);
    if config.webhook_endpoints(Some(caller.tenant.id)).await?.len() >= max_endpoints {
        return Err(ApiError::invalid("url", format!("At most {max_endpoints} webhook endpoints per tenant.")));
    }

    let secret = SigningSecret::generate_text();
    let now = call.api.clock.now();
    let endpoint = WebhookEndpoint {
        id: ids::new_id_at(now),
        tenant_id: caller.tenant.id,
        url,
        secret_protected: protect(&call.api, &[&secret])?,
        event_types,
        enabled: true,
        disabled_reason: None,
        disabled_at: None,
        created_at: now,
        failing_since: None,
    };
    config.upsert_webhook_endpoint(&endpoint).await?;
    let location = format!("{BASE_PATH}/webhooks/{}", ids::compact(endpoint.id));
    answers::created(&location, &endpoint_answer(&call.api, endpoint, Some(secret)))
}

async fn change(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let mut endpoint = find(&call, &caller).await?;
    let request = call.read::<EndpointChangeRequest>().await?;
    let mut errors = FieldErrors::default();
    if let Some(url) = request.url {
        url.trim().clone_into(&mut endpoint.url);
        check_url(&call.api, caller.tenant.id, &endpoint.url, &mut errors).await?;
    }

    if let Some(event_types) = request.event_types {
        endpoint.event_types = distinct(event_types);
        check_event_types(&endpoint.event_types, &mut errors);
    }

    errors.check()?;
    if let Some(enabled) = request.enabled.filter(|enabled| *enabled != endpoint.enabled) {
        endpoint.enabled = enabled;
        endpoint.disabled_reason = (!enabled).then(|| DISABLED_BY_OWNER.to_owned());
        endpoint.disabled_at = (!enabled).then(|| call.api.clock.now());
        endpoint.failing_since = endpoint.failing_since.filter(|_| !enabled);
    }

    call.api.storage.config.upsert_webhook_endpoint(&endpoint).await?;
    answers::ok(&endpoint_answer(&call.api, endpoint, None))
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let endpoint = find(&call, &caller).await?;
    let config = &call.api.storage.config;
    let in_use = || ApiError::conflict(USED_BY_ROUTES).reason("webhook_endpoint_in_use");
    let routes = config.inbound_routes_using_webhook_endpoint(endpoint.id).await?;
    if !routes.is_empty() {
        let routes: Vec<_> = routes.iter().map(|route| ids::compact(route.id)).collect();
        return Err(in_use().with("routes", routes));
    }

    let deleted = config.delete_webhook_endpoint(caller.tenant.id, endpoint.id).await;
    deleted.map_err(|error| if error.is_conflict() { in_use() } else { error.into() })?;
    answers::no_content()
}

async fn rotate_secret(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let mut endpoint = find(&call, &caller).await?;
    let fresh = SigningSecret::generate_text();
    let previous = secrets_of(&call.api, &endpoint).into_iter().next();
    let secrets: Vec<_> = std::iter::once(fresh.as_str()).chain(previous.as_deref()).collect();
    endpoint.secret_protected = protect(&call.api, &secrets)?;
    call.api.storage.config.upsert_webhook_endpoint(&endpoint).await?;
    answers::ok(&endpoint_answer(&call.api, endpoint, Some(fresh)))
}

async fn remove_previous_secret(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let mut endpoint = find(&call, &caller).await?;
    let secrets = secrets_of(&call.api, &endpoint);
    let [current, _, ..] = secrets.as_slice() else {
        return Err(ApiError::not_found("There is no previous secret: no rotation is in progress."));
    };
    endpoint.secret_protected = protect(&call.api, &[current])?;
    call.api.storage.config.upsert_webhook_endpoint(&endpoint).await?;
    answers::no_content()
}

async fn send_test(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let endpoint = find(&call, &caller).await?;
    if !endpoint.enabled {
        return Err(ApiError::conflict("The endpoint is disabled; enable it before sending a test event."));
    }

    let now = call.api.clock.now();
    let event_id = ids::new_id_at(now);
    let payload = json!({
        "id": format!("evt_{}", ids::compact(event_id)),
        "type": TEST_EVENT_TYPE,
        "timestamp": timestamps::iso_milliseconds(now),
        "data": {
            "endpoint_id": ids::compact(endpoint.id),
            "message": "This is a test event from EggMail.",
        },
    });
    let event =
        WebhookEventDraft { event_id, event_type: TEST_EVENT_TYPE.to_owned(), payload_json: payload.to_string() };
    let outbox = &call.api.storage.webhooks;
    let queued = outbox.enqueue_for_endpoint(caller.tenant.id, endpoint.id, &event, now).await?;
    let queued = queued.ok_or_else(|| ApiError::conflict("The endpoint is not active; try again in a moment."))?;
    answers::accepted(&QueuedEventAnswer { outbox_id: ids::compact(queued), status: "queued" })
}

async fn attempts(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let endpoint = find(&call, &caller).await?;
    let mut query = call.query();
    let limit = query.number("limit", 50, 1, 200);
    query.check()?;
    let attempts = call.api.storage.webhooks.attempts(caller.tenant.id, endpoint.id, limit).await?;
    answers::ok(&attempts.into_iter().map(attempt_answer).collect::<Vec<_>>())
}

async fn replay(call: Call) -> Answer {
    let caller = call.tenant(Scope::Webhooks).await?;
    let not_found = || ApiError::not_found("No finished or failed webhook event with that id.");
    let id = call.path_id("id").ok_or_else(not_found)?;
    if !call.api.storage.webhooks.replay(caller.tenant.id, id, call.api.clock.now()).await? {
        return Err(not_found());
    }

    answers::accepted(&QueuedEventAnswer { outbox_id: ids::compact(id), status: "queued" })
}

async fn find(call: &Call, caller: &TenantCaller) -> Result<WebhookEndpoint, ApiError> {
    let not_found = || ApiError::not_found("Webhook endpoint not found.");
    let id = call.path_id("id").ok_or_else(not_found)?;
    let endpoint = call.api.storage.config.webhook_endpoint(id).await?;
    endpoint.filter(|endpoint| endpoint.tenant_id == caller.tenant.id).ok_or_else(not_found)
}

async fn check_url(api: &Api, tenant_id: Uuid, url: &str, errors: &mut FieldErrors) -> Result<(), ApiError> {
    let allowed_networks = &api.webhook_networks.load(tenant_id).await?;
    let allow_http = api.settings().webhooks.allows_http;
    if let Err(problem) = (WebhookUrlRules { allow_http, allowed_networks }).check(url) {
        let hint =
            if allow_http { "" } else { " Enter a full https:// URL such as https://example.com/hooks/eggmail." };
        errors.add("url", format!("{problem}{hint}"));
    }

    Ok(())
}

fn check_event_types(event_types: &[String], errors: &mut FieldErrors) {
    let known = known_event_types();
    if event_types.is_empty() {
        errors.add("event_types", "Select at least one event type.");
    } else if event_types.len() > MAX_EVENT_TYPES || !event_types.iter().all(|name| known.contains(name.as_str())) {
        let known = known.into_iter().collect::<Vec<_>>().join(", ");
        errors.add("event_types", format!("Unknown event type. Known: {known}."));
    }
}

fn known_event_types() -> BTreeSet<&'static str> {
    let special = [events::ENDPOINT_DISABLED, TEST_EVENT_TYPE, EVERY_EVENT_TYPE];
    events::MESSAGE_EVENT_TYPES.into_iter().chain(events::INBOUND_EVENT_TYPES).chain(special).collect()
}

fn distinct(names: Vec<String>) -> Vec<String> {
    let mut distinct = Vec::with_capacity(names.len());
    for name in names {
        if !distinct.contains(&name) {
            distinct.push(name);
        }
    }

    distinct
}

fn protect(api: &Api, secrets: &[&str]) -> Result<Vec<u8>, ApiError> {
    Ok(api.secrets.protect(secrets.join(" ").as_bytes(), SecretPurpose::WebhookSecret)?)
}

fn secrets_of(api: &Api, endpoint: &WebhookEndpoint) -> Vec<String> {
    let secrets = api.secrets.unprotect(&endpoint.secret_protected, SecretPurpose::WebhookSecret).ok();
    let secrets = secrets.and_then(|secrets| String::from_utf8(secrets).ok()).unwrap_or_default();
    secrets.split_ascii_whitespace().map(str::to_owned).collect()
}

fn endpoint_answer(api: &Api, endpoint: WebhookEndpoint, secret: Option<String>) -> EndpointAnswer {
    EndpointAnswer {
        id: ids::compact(endpoint.id),
        secret_rotation_pending: secrets_of(api, &endpoint).len() > 1,
        url: endpoint.url,
        event_types: endpoint.event_types,
        enabled: endpoint.enabled,
        disabled_reason: endpoint.disabled_reason,
        disabled_at: optional_time(endpoint.disabled_at),
        created_at: timestamps::iso_milliseconds(endpoint.created_at),
        secret,
    }
}

fn attempt_answer(attempt: WebhookAttempt) -> AttemptAnswer {
    let outbox_id = ids::compact(attempt.outbox_id);
    let unix_milliseconds = attempt.at.unix_timestamp_nanos() / 1_000_000;
    AttemptAnswer {
        id: format!("{outbox_id}-{unix_milliseconds}"),
        outbox_id,
        event_type: attempt.event_type,
        at: timestamps::iso_milliseconds(attempt.at),
        status: attempt.status_code,
        duration_ms: u64::try_from(attempt.duration.as_millis()).unwrap_or(u64::MAX),
        error_class: attempt.error_class,
        snippet: attempt.response_snippet,
    }
}
