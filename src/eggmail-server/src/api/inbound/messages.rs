use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::response::Response;
use axum::routing::{get, post};
use bytes::Bytes;
use eggmail_core::{ids, timestamps};
use eggmail_mime::{AttachmentInfo, MessageParts, MimeMessage};
use eggmail_storage::records::{
    InboundActionKind, InboundActionState, InboundDmarcDisposition, InboundMessage, InboundMessageQuery,
    InboundRetryResult, InboundVerdict,
};
use eggmail_storage::rules::inbound_routing::has_filter;
use http::{HeaderName, HeaderValue, header};
use serde::Serialize;
use uuid::Uuid;

use crate::api::Api;
use crate::api::answers::{self, Answer, Listing, optional_id, optional_time};
use crate::api::authentication::{Scope, TenantCaller};
use crate::api::background::run_where_it_fits;
use crate::api::call::Call;
use crate::api::errors::{ApiError, ErrorCode};
use crate::inbound::actions::webhook_payload::disposition_name;
use crate::inbound::message_content::{ReadableHeader, ReadableMessage, download_name};

const MAX_BODY_BYTES: usize = 256 * 1024;
const MAX_ADDRESS_CHARS: usize = 320;
const MAX_MEDIA_TYPE_LENGTH: usize = 127;
const BINARY: &str = "application/octet-stream";
const ORIGINAL_CONTENT_TYPE: HeaderName = HeaderName::from_static("x-original-content-type");
const NOTHING_MAY_RUN: HeaderValue = HeaderValue::from_static("default-src 'none'; sandbox");

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct MessageAnswer {
    id: String,
    domain_id: String,
    domain: String,
    received_at: String,
    remote_ip: String,
    helo: Option<String>,
    tls: bool,
    from: String,
    to: String,
    subject: Option<String>,
    size: i64,
    auth: AuthAnswer,
    dmarc_flagged: bool,
    route_id: Option<String>,
    action: ActionAnswer,
    has_raw: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    content: Option<ContentAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AuthAnswer {
    spf: VerdictAnswer,
    spf_helo: VerdictAnswer,
    dkim: VerdictAnswer,
    dmarc: VerdictAnswer,
    arc: VerdictAnswer,
}

#[derive(Serialize)]
struct VerdictAnswer {
    result: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ActionAnswer {
    kind: &'static str,
    state: &'static str,
    attempts: i64,
    retry_generation: i64,
    next_attempt_at: Option<String>,
    finished_at: Option<String>,
    last_error: Option<String>,
    forward_message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    note: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    current_kind: Option<&'static str>,
}

#[derive(Default, Serialize)]
struct ContentAnswer {
    state: &'static str,
    headers: Vec<HeaderAnswer>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    html: Option<String>,
    truncated: bool,
    attachments: Vec<AttachmentAnswer>,
}

#[derive(Serialize)]
struct HeaderAnswer {
    name: String,
    value: String,
}

#[derive(Serialize)]
struct AttachmentAnswer {
    index: usize,
    filename: Option<String>,
    content_type: String,
    size: usize,
    content_id: Option<String>,
    disposition: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UsageAnswer {
    messages: i64,
    body_bytes: i64,
    pending: i64,
    failed: i64,
    oldest_pending_at: Option<String>,
}

#[derive(Serialize)]
struct ErasedAnswer {
    deleted: u64,
}

#[derive(Serialize)]
struct RetryAnswer {
    id: String,
    action: ActionAnswer,
}

struct Download {
    content: Bytes,
    content_type: &'static str,
    file_name: String,
    original_content_type: Option<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/inbound/usage", get(usage))
        .route("/inbound/messages", get(list).delete(erase))
        .route("/inbound/messages/{id}", get(show).delete(remove))
        .route("/inbound/messages/{id}/raw", get(raw))
        .route("/inbound/messages/{id}/attachments/{index}", get(attachment))
        .route("/inbound/messages/{id}/retry", post(retry))
}

async fn usage(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let mut query = call.query();
    let domain_id = query.id("domainId");
    query.check()?;
    let usage = call.api.storage.inbound.usage(Some(caller.tenant.id), domain_id).await?;
    answers::ok(&UsageAnswer {
        messages: usage.messages,
        body_bytes: usage.body_bytes,
        pending: usage.pending,
        failed: usage.failed,
        oldest_pending_at: optional_time(usage.oldest_pending_at),
    })
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let mut query = call.query();
    let (limit, cursor) = (query.number("limit", 50, 1, 200), query.cursor());
    let filter = read_filter(&call, caller.tenant.id);
    query.check()?;
    let search = InboundMessageQuery { limit, cursor, ..filter? };
    let page = call.api.storage.inbound.search(&search).await.map_err(ApiError::of_page)?;
    let to_answer = |message| message_answer(message, None, None);
    answers::ok(&Listing { items: page.items.into_iter().map(to_answer).collect(), next_cursor: page.next_cursor })
}

async fn erase(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundWrite).await?;
    let filter = read_filter(&call, caller.tenant.id)?;
    if !has_filter(&filter) {
        let problem = "Name at least one filter (domainId, recipient, sender, subject, route, action, state, dmarc, \
                       dmarcFlagged, from, to): the call never deletes everything.";
        return Err(ApiError::invalid("filter", problem));
    }

    let deleted = call.api.storage.inbound.delete_matching(&filter).await?;
    answers::ok(&ErasedAnswer { deleted })
}

fn read_filter(call: &Call, tenant_id: Uuid) -> Result<InboundMessageQuery, ApiError> {
    let mut query = call.query();
    let one_of = |names: String| format!("Must be one of: {names}.");
    let kinds = one_of(InboundActionKind::all_names());
    let states = one_of(InboundActionState::all_names());
    let verdicts = InboundVerdict::all_names();
    let filter = InboundMessageQuery {
        domain_id: query.id("domainId"),
        recipient: query.text("recipient", MAX_ADDRESS_CHARS),
        sender: query.text("sender", MAX_ADDRESS_CHARS),
        subject_contains: query.text("subject", 200),
        route_id: query.id("route"),
        action_kind: query.one_of("action", InboundActionKind::of_name, kinds),
        action_state: query.one_of("state", InboundActionState::of_name, states),
        dmarc: query.one_of("dmarc", InboundVerdict::of_name, format!("Must be a verdict: {verdicts}.")),
        dmarc_flagged: query.flag("dmarcFlagged"),
        from: query.time("from"),
        to: query.time("to"),
        ..InboundMessageQuery::of_tenant(tenant_id)
    };
    query.check()?;
    Ok(filter)
}

async fn show(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let message = find(&call, &caller).await?;
    let content = match stored_raw(&call.api, &message).await {
        Ok(raw) => run_where_it_fits(raw.len(), move || Ok(content_answer(&raw))).await?,
        Err(error) if matches!(error.code, ErrorCode::InboundBodyGone | ErrorCode::ObjectMissing) => {
            ContentAnswer { state: "no_body", ..ContentAnswer::default() }
        }
        Err(error) => return Err(error),
    };
    let route = match message.route_id {
        Some(route_id) => call.api.storage.config.inbound_route(caller.tenant.id, route_id).await?,
        None => None,
    };
    answers::ok(&message_answer(message, Some(content), route.map(|route| route.action_kind.name())))
}

async fn raw(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let message = find(&call, &caller).await?;
    download(Download {
        content: stored_raw(&call.api, &message).await?,
        content_type: "message/rfc822",
        file_name: format!("{}.eml", ids::compact(message.id)),
        original_content_type: None,
    })
}

async fn attachment(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundRead).await?;
    let message = find(&call, &caller).await?;
    let raw = stored_raw(&call.api, &message).await?;
    let index = Some(call.path_value("index")).filter(|index| index.bytes().all(|byte| byte.is_ascii_digit()));
    let index: usize = index.and_then(|index| index.parse().ok()).ok_or_else(unknown_attachment)?;
    download(run_where_it_fits(raw.len(), move || attachment_at(&raw, index)).await?)
}

fn attachment_at(raw: &[u8], index: usize) -> Result<Download, ApiError> {
    let message = MimeMessage::parse(raw);
    let parts = MessageParts::of(&message);
    let part = parts.attachments.get(index).ok_or_else(unknown_attachment)?;
    let info = AttachmentInfo::of(part);
    Ok(Download {
        content: Bytes::from(part.decoded_body().into_owned()),
        content_type: BINARY,
        file_name: download_name(info.file_name.as_deref(), &format!("attachment-{index}")),
        original_content_type: Some(info.content_type),
    })
}

async fn remove(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundWrite).await?;
    let id = call.path_id("id").ok_or_else(unknown_message)?;
    if call.api.storage.inbound.delete(caller.tenant.id, id).await? {
        answers::no_content()
    } else {
        Err(unknown_message())
    }
}

async fn retry(call: Call) -> Answer {
    let caller = call.tenant(Scope::InboundWrite).await?;
    let id = call.path_id("id").ok_or_else(unknown_message)?;
    match call.api.storage.inbound.retry(caller.tenant.id, id, call.api.clock.now()).await? {
        InboundRetryResult::Queued => {}
        InboundRetryResult::NotFound => return Err(unknown_message()),
        InboundRetryResult::NotRetryable => {
            let detail = "Only a webhook or forward action whose message body is still stored can be repeated.";
            return Err(ApiError::conflict(detail).reason("not_retryable"));
        }
        InboundRetryResult::AlreadyPending => {
            return Err(ApiError::conflict("The action is pending already.").reason("already_pending"));
        }
    }

    (call.api.wake_inbound_actions)();
    let message = find(&call, &caller).await?;
    answers::accepted(&RetryAnswer { id: ids::compact(message.id), action: action_answer(&message, None) })
}

async fn find(call: &Call, caller: &TenantCaller) -> Result<InboundMessage, ApiError> {
    let id = call.path_id("id").ok_or_else(unknown_message)?;
    call.api.storage.inbound.message(caller.tenant.id, id).await?.ok_or_else(unknown_message)
}

async fn stored_raw(api: &Api, message: &InboundMessage) -> Result<Bytes, ApiError> {
    let stored = if message.has_raw { api.storage.inbound.raw(message.tenant_id, message.id).await? } else { None };
    let gone = "The message has no stored body any more (discarded, forwarded, or past its retention).";
    let stored = stored.ok_or_else(|| ApiError::new(ErrorCode::InboundBodyGone, gone))?;
    Ok(api.bodies.read(stored).await?)
}

fn unknown_message() -> ApiError {
    ApiError::not_found("Message not found.")
}

fn unknown_attachment() -> ApiError {
    ApiError::not_found("Attachment not found.")
}

fn download(download: Download) -> Answer {
    let disposition = format!("attachment; filename=\"{}\"", download.file_name);
    let mut response = Response::new(Body::from(download.content));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(download.content_type));
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::try_from(disposition).map_err(ApiError::failed)?);
    headers.insert(header::CONTENT_SECURITY_POLICY, NOTHING_MAY_RUN);
    if let Some(claimed) = download.original_content_type {
        let claimed = if is_media_type(&claimed) { claimed.as_str() } else { BINARY };
        headers.insert(ORIGINAL_CONTENT_TYPE, HeaderValue::try_from(claimed).map_err(ApiError::failed)?);
    }

    Ok(response)
}

fn is_media_type(text: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'/' | b'.' | b'+' | b'-' | b'_');
    (1..=MAX_MEDIA_TYPE_LENGTH).contains(&text.len())
        && text.bytes().all(is_allowed)
        && text.matches('/').count() == 1
}

fn content_answer(raw: &[u8]) -> ContentAnswer {
    let message = MimeMessage::parse(raw);
    let readable = ReadableMessage::of(&message, MAX_BODY_BYTES);
    let to_header = |ReadableHeader { name, value }| HeaderAnswer { name, value };
    ContentAnswer {
        state: "available",
        headers: readable.headers.into_iter().map(to_header).collect(),
        text: readable.text.map(|text| text.into_owned()),
        html: readable.html.map(|html| html.into_owned()),
        truncated: readable.is_truncated,
        attachments: readable.attachments.into_iter().enumerate().map(attachment_answer).collect(),
    }
}

fn attachment_answer((index, attachment): (usize, AttachmentInfo)) -> AttachmentAnswer {
    AttachmentAnswer {
        index,
        disposition: disposition_name(&attachment),
        filename: attachment.file_name,
        content_type: attachment.content_type,
        size: attachment.size,
        content_id: attachment.content_id,
    }
}

fn message_answer(
    message: InboundMessage,
    content: Option<ContentAnswer>,
    current_kind: Option<&'static str>,
) -> MessageAnswer {
    let action = action_answer(&message, current_kind);
    let auth = message.auth;
    let verdict = |verdict: InboundVerdict, domain: Option<String>, policy: Option<String>| VerdictAnswer {
        result: verdict.name(),
        domain,
        policy,
    };
    MessageAnswer {
        id: ids::compact(message.id),
        domain_id: ids::compact(message.domain_id),
        domain: message.domain,
        received_at: timestamps::iso_milliseconds(message.received_at),
        remote_ip: message.remote_address,
        helo: message.helo,
        tls: message.tls_used,
        from: message.envelope_from,
        to: message.envelope_to,
        subject: message.subject,
        size: message.size,
        auth: AuthAnswer {
            spf: verdict(auth.spf, auth.spf_domain, None),
            spf_helo: verdict(auth.spf_helo, None, None),
            dkim: verdict(auth.dkim, auth.dkim_domain, None),
            dmarc: verdict(auth.dmarc, None, auth.dmarc_policy),
            arc: verdict(auth.arc, None, None),
        },
        dmarc_flagged: message.disposition == InboundDmarcDisposition::Flagged,
        route_id: optional_id(message.route_id),
        action,
        has_raw: message.has_raw,
        content,
    }
}

fn action_answer(message: &InboundMessage, current_kind: Option<&'static str>) -> ActionAnswer {
    ActionAnswer {
        kind: message.action_kind.name(),
        state: message.action_state.name(),
        attempts: message.action_attempts,
        retry_generation: message.retry_generation,
        next_attempt_at: optional_time(message.action_next_attempt_at),
        finished_at: optional_time(message.action_finished_at),
        last_error: message.action_last_error.clone(),
        forward_message_id: optional_id(message.forward_message_id),
        note: message.action_note.clone(),
        current_kind,
    }
}
