use std::sync::Arc;

use axum::Router;
use axum::response::Response;
use axum::routing::post;
use bytes::Bytes;
use eggmail_core::ids;
use eggmail_mime::line_endings::{BareCr, to_crlf};
use eggmail_storage::records::{IdempotencyKey, IntakeResult, MessageSource};
use http::{HeaderMap, HeaderName, HeaderValue};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::Api;
use super::answers::{self, Answer};
use super::authentication::{Scope, TenantCaller};
use super::background::run_where_it_fits;
use super::call::Call;
use super::composer::{self, ComposedMessage, Envelope, SendRequest};
use super::errors::{ApiError, ErrorCode, FieldErrors};
use super::json::{Base64Bytes, declared_length};
use super::send_budget::Reservation;
use super::unsubscribe::with_links;
use crate::submission::Submission;

const IDEMPOTENCY_KEY: HeaderName = HeaderName::from_static("idempotency-key");
const IDEMPOTENCY_KEY_AS_WRITTEN: &str = "Idempotency-Key";
pub const IDEMPOTENT_REPLAYED: HeaderName = HeaderName::from_static("idempotent-replayed");
const MAX_KEY_LENGTH: usize = 255;
pub const MAILBOX_KEY_PREFIX: &str = "mailbox:";
const RESERVED_KEY_PREFIXES: [&str; 3] = ["inbound:", "eggmail-", MAILBOX_KEY_PREFIX];

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SendRawRequest {
    from: Option<String>,
    to: Option<Vec<String>>,
    raw: Option<Base64Bytes>,
    store_attachments: Option<bool>,
}

#[derive(Serialize)]
struct SendAnswer {
    id: String,
    status: &'static str,
    recipients: usize,
}

struct Sending {
    message: ComposedMessage,
    store_attachments: Option<bool>,
    idempotency_key: Option<String>,
    fingerprint: String,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/messages", post(send)).route("/messages/raw", post(send_raw))
}

async fn send(call: Call) -> Answer {
    let caller = call.tenant(Scope::Send).await?;
    let idempotency_key = idempotency_key(call.headers())?;
    let _reservation = reserve(&call)?;
    let request = call.read_message::<SendRequest>().await?;
    let store_attachments = request.value.store_attachments;
    let has_unsubscribe_link = request.value.one_click_unsubscribe;
    let (settings, clock) = (Arc::clone(&call.api.settings), Arc::clone(&call.api.clock));
    let compose = move || composer::compose(request.value, &settings.settings, clock);
    let mut message = run_where_it_fits(request.size, compose).await?;
    if has_unsubscribe_link {
        let recipients = &message.envelope.recipients;
        message.content = with_links(&call.api.unsubscribe_links, caller.tenant.id, recipients, &message.content)?;
    }

    let fingerprint = format!("messages\n{}", request.digest);
    submit(&call, &caller, Sending { message, store_attachments, idempotency_key, fingerprint }).await
}

async fn send_raw(call: Call) -> Answer {
    let caller = call.tenant(Scope::Send).await?;
    let idempotency_key = idempotency_key(call.headers())?;
    let _reservation = reserve(&call)?;
    let request = call.read_message::<SendRawRequest>().await?;
    let SendRawRequest { from, to, raw, store_attachments } = request.value;
    let raw = raw.map(|Base64Bytes(raw)| raw).unwrap_or_default();
    let mut errors = FieldErrors::default();
    if raw.is_empty() {
        errors.add("raw", "A base64 encoded RFC 5322 message is required.");
    }

    let settings = call.api.settings();
    composer::check_size(raw.len(), settings)?;
    let envelope = composer::read_envelope(from.as_deref(), to.as_deref(), settings.smtp.max_recipients, errors)?;
    let to_message = move || Ok(Bytes::from(to_crlf(&raw, BareCr::ConvertToCrlf).into_owned()));
    let content = run_where_it_fits(request.size, to_message).await?;
    let message = ComposedMessage { content, envelope, tags: Vec::new() };
    let fingerprint = format!("raw\n{}", request.digest);
    submit(&call, &caller, Sending { message, store_attachments, idempotency_key, fingerprint }).await
}

pub fn reserve(call: &Call) -> Result<Reservation<'_>, ApiError> {
    if !call.api.mail_gate.is_open() {
        return Err(ApiError::not_ready("The server is not accepting mail: its storage is being switched."));
    }

    let largest = call.api.limits().max_send_body_size as u64;
    call.api.send_budget.reserve(declared_length(call.headers()).unwrap_or(largest).min(largest))
}

async fn submit(call: &Call, caller: &TenantCaller, sending: Sending) -> Answer {
    let Sending { message: ComposedMessage { content, envelope, tags }, store_attachments, .. } = sending;
    let recipients = envelope.distinct_recipients();
    let Envelope { from, recipients: envelope_recipients } = envelope;
    let idempotency = sending.idempotency_key.map(|key| IdempotencyKey {
        key,
        fingerprint: Some(sending.fingerprint.clone()),
        lifetime: None,
    });
    let submission = Submission {
        message_id: None,
        tenant: &caller.tenant,
        source: MessageSource::Api,
        envelope_from: from,
        recipients: envelope_recipients,
        message: content,
        received_header: &[],
        remote_address: Some(call.client.address.to_string()),
        authenticated: Some(caller.caller.name.clone()),
        idempotency,
        store_attachments,
        tags,
    };
    match call.api.submitter.submit(submission).await? {
        IntakeResult::Accepted(message_id) => {
            (call.api.wake_delivery)();
            queued(message_id, recipients)
        }
        IntakeResult::DuplicateIdempotencyKey { fingerprint: Some(earlier), .. } if earlier != sending.fingerprint => {
            Err(key_used_differently())
        }
        IntakeResult::DuplicateIdempotencyKey { message_id, .. } => {
            let mut answer = queued(message_id, recipients)?;
            answer.headers_mut().insert(IDEMPOTENT_REPLAYED, HeaderValue::from_static("true"));
            Ok(answer)
        }
    }
}

pub fn key_used_differently() -> ApiError {
    let detail = "This Idempotency-Key was already used with a different request body.";
    ApiError::new(ErrorCode::IdempotencyConflict, detail)
}

fn queued(message_id: Uuid, recipients: usize) -> Result<Response, ApiError> {
    answers::accepted(&SendAnswer { id: ids::compact(message_id), status: "queued", recipients })
}

pub fn idempotency_key(headers: &HeaderMap) -> Result<Option<String>, ApiError> {
    let Some(key) = headers.get(IDEMPOTENCY_KEY).filter(|key| !key.is_empty()) else {
        return Ok(None);
    };
    let is_usable = key.len() <= MAX_KEY_LENGTH && key.as_bytes().iter().all(u8::is_ascii_graphic);
    let refuse = |problem: &'static str| ApiError::invalid(IDEMPOTENCY_KEY_AS_WRITTEN, problem);
    let key = key.to_str().ok().filter(|_| is_usable);
    let key = key.ok_or_else(|| refuse("1 to 255 printable ASCII characters without spaces."))?;
    let is_reserved = |prefix: &str| key.get(..prefix.len()).is_some_and(|start| start.eq_ignore_ascii_case(prefix));
    if RESERVED_KEY_PREFIXES.into_iter().any(is_reserved) {
        return Err(refuse("Keys that start with inbound:, eggmail- or mailbox: are reserved for the server."));
    }

    Ok(Some(key.to_owned()))
}
