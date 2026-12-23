use std::collections::HashSet;
use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use bytes::Bytes;
use eggmail_core::{EmailAddress, ids, timestamps};
use eggmail_mime::Mailbox;
use eggmail_storage::records::{
    AttachmentInfo, CancelResult, CancelledDelivery, MessageDetail, MessageEvent, MessageEventType, MessageQuery, MessageSource,
    MessageSummary, RecordedContent, TlsInfo,
};
use eggmail_storage::{StorageError, StorageErrorKind};
use eggmail_webhooks::events;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use uuid::Uuid;

use super::Api;
use super::answers::{self, Answer, Listing};
use super::authentication::{Scope, TenantCaller};
use super::call::Call;
use super::composer;
use super::errors::{ApiError, ErrorCode, FieldErrors};
use super::text::{is_blank, is_longer_than};
use crate::stored_bodies::BodyUnavailable;
use crate::submission::Submission;

const MAX_ADDRESS_CHARS: usize = 320;
const MAX_CANCELLED_RECIPIENTS: usize = 200;
const RECIPIENTS_IN_LISTING: usize = 5;
const UNKNOWN_MESSAGE: &str = "No message with that id (unknown, or older than the event retention).";
const CANCELLED_STATUS: &str = "cancelled";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct SummaryAnswer {
    id: String,
    received_at: String,
    subject: String,
    from: String,
    recipients: Vec<String>,
    recipient_count: i64,
    status: String,
    size: i64,
    tags: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DetailAnswer {
    id: String,
    tenant_id: String,
    received_at: String,
    subject: String,
    from: String,
    recipients: Vec<String>,
    recipient_count: i64,
    status: String,
    size: i64,
    content: ContentAnswer,
    raw_retained: bool,
    tags: Vec<String>,
}

#[derive(Default, Serialize)]
struct ContentAnswer {
    state: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    html: Option<String>,
    attachments: Vec<AttachmentAnswer>,
    truncated: bool,
}

#[derive(Serialize)]
struct AttachmentAnswer {
    filename: String,
    content_type: Option<String>,
    size: u64,
    content_id: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EventAnswer {
    id: String,
    #[serde(rename = "type")]
    event_type: &'static str,
    at: String,
    recipient: Option<String>,
    smtp_code: Option<u16>,
    enhanced_code: Option<String>,
    message: Option<String>,
    mx_host: Option<String>,
    route: Option<String>,
    tls: Option<TlsAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TlsAnswer {
    used: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    cipher: Option<String>,
    verified: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_issuer: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    peer_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    policy_errors: Option<String>,
    start_tls_advertised: bool,
    plaintext_fallback: bool,
}

#[derive(Serialize)]
struct ResendAnswer {
    id: String,
    recomposed: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CancelRequest {
    recipients: Option<Vec<String>>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct CancelAnswer {
    id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    status: Option<String>,
    cancelled: Vec<String>,
    in_flight: Vec<String>,
    transfer_held: Vec<String>,
    not_waiting: Vec<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/messages", get(list))
        .route("/messages/{id}", get(detail))
        .route("/messages/{id}/events", get(list_events))
        .route("/messages/{id}/content", get(content))
        .route("/messages/{id}/resend", post(resend))
        .route("/messages/{id}/cancel", post(cancel))
}

async fn list(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    require_history(&call.api)?;
    let tenant_id = caller.tenant.id;
    let mut query = call.query();
    let search = MessageQuery {
        tenant_id: Some(tenant_id),
        recipient: query.text("recipient", MAX_ADDRESS_CHARS),
        sender: query.text("sender", MAX_ADDRESS_CHARS),
        subject_contains: query.text("subject", 200),
        status: query.text("status", 32),
        tag: query.text("tag", 64),
        from: query.time("from"),
        to: query.time("to"),
        limit: query.number("limit", 50, 1, 200),
        cursor: query.cursor(),
    };
    query.check()?;
    let history = &call.api.storage.history;
    let page = history.search(&search).await.map_err(|error| match error.kind() {
        StorageErrorKind::InvalidInput => ApiError::invalid("cursor", "Not a valid cursor."),
        _ => error.into(),
    })?;
    let ids: Vec<Uuid> = page.items.iter().map(|summary| summary.message_id).collect();
    let mut recipients = history.recipients(tenant_id, &ids, RECIPIENTS_IN_LISTING).await?;
    let to_answer = |summary: MessageSummary| SummaryAnswer {
        id: ids::compact(summary.message_id),
        received_at: timestamps::iso_milliseconds(summary.received_at),
        subject: summary.subject.unwrap_or_default(),
        from: summary.envelope_from,
        recipients: recipients.remove(&summary.message_id).unwrap_or_default(),
        recipient_count: summary.recipient_count,
        status: summary.status,
        size: summary.size,
        tags: summary.tags,
    };
    answers::ok(&Listing { items: page.items.into_iter().map(to_answer).collect(), next_cursor: page.next_cursor })
}

async fn detail(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    require_history(&call.api)?;
    let MessageDetail { summary, content, recipients, raw_retained } = find(&call, &caller).await?;
    let recorded_subject = match &content {
        RecordedContent::Available(content) => content.subject.clone(),
        RecordedContent::Expired | RecordedContent::NotRecorded => None,
    };
    answers::ok(&DetailAnswer {
        id: ids::compact(summary.message_id),
        tenant_id: ids::compact(summary.tenant_id),
        received_at: timestamps::iso_milliseconds(summary.received_at),
        subject: summary.subject.or(recorded_subject).unwrap_or_default(),
        from: summary.envelope_from,
        recipients,
        recipient_count: summary.recipient_count,
        status: summary.status,
        size: summary.size,
        content: content_answer(content),
        raw_retained,
        tags: summary.tags,
    })
}

async fn list_events(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    require_history(&call.api)?;
    let message_id = find(&call, &caller).await?.summary.message_id;
    let events = call.api.storage.history.events(caller.tenant.id, message_id).await?;
    answers::ok(&events.into_iter().map(event_answer).collect::<Vec<_>>())
}

async fn content(call: Call) -> Answer {
    let caller = call.tenant(Scope::Read).await?;
    require_history(&call.api)?;
    let detail = find(&call, &caller).await?;
    match detail.content {
        RecordedContent::Expired => Err(body_expired(&call.api, detail.summary.received_at)),
        RecordedContent::NotRecorded => Err(content_not_recorded()),
        available @ RecordedContent::Available(_) => answers::ok(&content_answer(available)),
    }
}

async fn resend(call: Call) -> Answer {
    let caller = call.tenant(Scope::Send).await?;
    require_history(&call.api)?;
    let detail = find(&call, &caller).await?;
    let from = EmailAddress::parse(&detail.summary.envelope_from, true).ok().filter(|from| !from.is_null());
    let from = from.ok_or_else(|| ApiError::conflict("A message without a sender (a bounce) cannot be resent."))?;
    let recipients = detail.recipients.iter().filter_map(|recipient| EmailAddress::parse(recipient, true).ok());
    let recipients: Vec<_> = recipients.collect();
    if recipients.is_empty() {
        return Err(ApiError::conflict("The message has no recipients left to resend to."));
    }

    let retained = retained_raw(&call.api, &caller, &detail).await?;
    let recomposed = retained.is_none();
    let message = match retained {
        Some(raw) => raw,
        None => recompose(&call.api, &detail, &from, &recipients)?,
    };
    let submission = Submission {
        tenant: &caller.tenant,
        source: MessageSource::Api,
        envelope_from: from,
        recipients,
        message,
        received_header: &[],
        remote_address: Some(call.client.address.to_string()),
        authenticated: Some(caller.caller.name.clone()),
        idempotency: None,
        store_attachments: None,
        tags: Vec::new(),
    };
    let message_id = call.api.submitter.submit(submission).await?.message_id();
    (call.api.wake_delivery)();
    answers::accepted(&ResendAnswer { id: ids::compact(message_id), recomposed })
}

async fn cancel(call: Call) -> Answer {
    let caller = call.tenant(Scope::Send).await?;
    let (tenant_id, message_id) = (caller.tenant.id, message_id(&call)?);
    let named = if call.has_body() { call.read::<CancelRequest>().await?.recipients } else { None };
    let named = named.map(|recipients| addresses(&recipients)).transpose()?;
    let storage = &call.api.storage;
    let webhooks = storage.webhooks.clone();
    let cancel_events = Arc::new(move |cancelled: &CancelledDelivery| {
        let is_watched = webhooks.may_have_subscribers(cancelled.tenant_id, events::CANCELLED);
        is_watched.then(|| events::for_cancelled(cancelled))
    });
    let now = call.api.clock.now();
    let result = storage.queue.cancel(tenant_id, message_id, named.as_deref(), now, Some(cancel_events)).await?;
    let has_history = storage.options().records_history();
    if !result.cancelled.is_empty() {
        let detail = if has_history { storage.history.message(tenant_id, message_id).await? } else { None };
        return answers::ok(&CancelAnswer {
            id: ids::compact(message_id),
            status: detail.map(|detail| detail.summary.status),
            cancelled: result.cancelled,
            in_flight: result.in_flight,
            transfer_held: result.transfer_held,
            not_waiting: result.not_waiting,
        });
    }

    if !result.in_flight.is_empty() {
        let detail = "Every recipient that is still waiting is being delivered right now. Try again when the attempt \
                      has ended (a recipient that is deferred can be cancelled between attempts).";
        return Err(nothing_cancelled(&result, detail));
    }

    if !result.transfer_held.is_empty() {
        let detail = "A storage backend switch holds the waiting recipients, so they cannot be cancelled until the \
                      switch is finished or rolled back.";
        return Err(nothing_cancelled(&result, detail));
    }

    let none_of_the_named = "None of the named recipients is waiting for delivery.";
    if !has_history {
        let is_unknown = result.waiting == 0;
        return Err(if is_unknown { unknown_message() } else { nothing_cancelled(&result, none_of_the_named) });
    }

    let status = find(&call, &caller).await?.summary.status;
    if is_already_cancelled(&call.api, tenant_id, message_id, &status, named.as_deref(), &result).await? {
        let id = ids::compact(message_id);
        return answers::ok(&CancelAnswer { id, status: Some(status), ..CancelAnswer::default() });
    }

    let detail = if result.waiting == 0 {
        "No recipient of this message is waiting for delivery: each is delivered, failed, expired, suppressed or \
         already cancelled."
    } else {
        none_of_the_named
    };
    Err(nothing_cancelled(&result, detail))
}

async fn is_already_cancelled(
    api: &Api,
    tenant_id: Uuid,
    message_id: Uuid,
    status: &str,
    named: Option<&[String]>,
    result: &CancelResult,
) -> Result<bool, StorageError> {
    let Some(named) = named else {
        return Ok(result.waiting == 0 && status == CANCELLED_STATUS);
    };
    let events = api.storage.history.events(tenant_id, message_id).await?;
    let cancelled = events.into_iter().filter(|event| event.event_type == MessageEventType::Cancelled);
    let cancelled: HashSet<_> = cancelled.filter_map(|event| Some(event.recipient?.to_lowercase())).collect();
    Ok(named.iter().all(|recipient| cancelled.contains(&recipient.to_lowercase())))
}

fn addresses(recipients: &[String]) -> Result<Vec<String>, ApiError> {
    if recipients.is_empty() || recipients.len() > MAX_CANCELLED_RECIPIENTS {
        let problem = format!(
            "Name 1 to {MAX_CANCELLED_RECIPIENTS} recipients, or leave the member out to cancel every recipient that is \
             still waiting."
        );
        return Err(ApiError::invalid("recipients", problem));
    }

    let mut errors = FieldErrors::default();
    let mut addresses = Vec::with_capacity(recipients.len());
    for (index, recipient) in recipients.iter().enumerate() {
        let is_usable = !is_blank(Some(recipient)) && !is_longer_than(recipient, MAX_ADDRESS_CHARS);
        match EmailAddress::parse(recipient.trim(), true) {
            Ok(address) if is_usable => addresses.push(address.to_string()),
            _ => errors.add(format!("recipients[{index}]"), "Enter a valid email address."),
        }
    }

    errors.check()?;
    Ok(addresses)
}

async fn retained_raw(
    api: &Api,
    caller: &TenantCaller,
    detail: &MessageDetail,
) -> Result<Option<Bytes>, ApiError> {
    if !detail.raw_retained {
        return Ok(None);
    }

    match api.storage.history.retained_raw(caller.tenant.id, detail.summary.message_id).await? {
        Some(body) => match api.bodies.read(body).await {
            Ok(raw) => Ok(Some(raw)),
            Err(BodyUnavailable::Missing) => Ok(None),
            Err(unavailable) => Err(unavailable.into()),
        },
        None => Ok(None),
    }
}

fn recompose(
    api: &Api,
    detail: &MessageDetail,
    from: &EmailAddress,
    recipients: &[EmailAddress],
) -> Result<Bytes, ApiError> {
    let content = match &detail.content {
        RecordedContent::Available(content) => content,
        RecordedContent::Expired => return Err(body_expired(api, detail.summary.received_at)),
        RecordedContent::NotRecorded => return Err(content_not_recorded()),
    };
    if !content.attachments.is_empty() {
        let detail = "The message had attachments that were not stored, so it cannot be resent.";
        return Err(ApiError::new(ErrorCode::AttachmentsNotStored, detail));
    }

    if content.truncated {
        let detail =
            "The stored content was truncated, so it cannot be re-composed. Send the message again from the original.";
        return Err(ApiError::conflict(detail));
    }

    let refuse = |problem: String| ApiError::conflict(format!("The message cannot be re-composed: {problem}"));
    let mailbox_of = |address: &EmailAddress| {
        Mailbox::new(None, address.clone()).map_err(|error| refuse(error.to_string()))
    };
    let is_international = from.is_international() || recipients.iter().any(EmailAddress::is_international);
    let clock = Arc::clone(&api.clock);
    let mut builder = composer::builder_for(Some(from.domain()), is_international, api.settings(), clock);
    builder.from = Some(mailbox_of(from)?);
    if let [only_recipient] = recipients {
        builder.to.push(mailbox_of(only_recipient)?);
    }

    let is_written = |text: &String| !text.is_empty();
    builder.subject = Some(content.subject.clone().or_else(|| detail.summary.subject.clone()).unwrap_or_default());
    builder.html_body = content.html.clone().filter(is_written);
    builder.text_body = content.text.clone().filter(is_written);
    if builder.text_body.is_none() && builder.html_body.is_none() {
        builder.text_body = Some(String::new());
    }

    let built = builder.build().map_err(|error| refuse(error.to_string()))?;
    Ok(built.content.into())
}

async fn find(call: &Call, caller: &TenantCaller) -> Result<MessageDetail, ApiError> {
    let detail = call.api.storage.history.message(caller.tenant.id, message_id(call)?).await?;
    detail.ok_or_else(unknown_message)
}

fn message_id(call: &Call) -> Result<Uuid, ApiError> {
    call.path_id("id").ok_or_else(unknown_message)
}

fn require_history(api: &Api) -> Result<(), ApiError> {
    if api.storage.options().records_history() {
        return Ok(());
    }

    let detail = "History:Mode is StatsOnly; per-message data is not stored.";
    Err(ApiError::new(ErrorCode::HistoryNotRecorded, detail).with("history_mode", "StatsOnly"))
}

fn unknown_message() -> ApiError {
    ApiError::new(ErrorCode::MessageNotFound, UNKNOWN_MESSAGE)
}

fn body_expired(api: &Api, received_at: OffsetDateTime) -> ApiError {
    let retention_days = api.storage.options().content.retention_days;
    let expired_at = received_at + time::Duration::days(retention_days.into());
    ApiError::new(ErrorCode::BodyExpired, "The message content has expired and was removed.")
        .with("expired_at", timestamps::iso_milliseconds(expired_at))
        .with("retention_days", retention_days)
}

fn content_not_recorded() -> ApiError {
    let detail = "The content of this message was not recorded (Content:Mode=None).";
    ApiError::new(ErrorCode::ContentNotRecorded, detail)
}

fn nothing_cancelled(result: &CancelResult, detail: &'static str) -> ApiError {
    ApiError::conflict(detail)
        .with("inFlight", result.in_flight.clone())
        .with("transferHeld", result.transfer_held.clone())
        .with("notWaiting", result.not_waiting.clone())
}

fn content_answer(content: RecordedContent) -> ContentAnswer {
    match content {
        RecordedContent::Available(content) => ContentAnswer {
            state: "available",
            text: content.text,
            html: content.html,
            attachments: content.attachments.into_iter().map(attachment_answer).collect(),
            truncated: content.truncated,
        },
        RecordedContent::Expired => ContentAnswer { state: "body_expired", ..ContentAnswer::default() },
        RecordedContent::NotRecorded => ContentAnswer { state: "not_recorded", ..ContentAnswer::default() },
    }
}

fn attachment_answer(attachment: AttachmentInfo) -> AttachmentAnswer {
    AttachmentAnswer {
        filename: attachment.file_name.unwrap_or_else(|| "attachment".to_owned()),
        content_type: attachment.content_type,
        size: attachment.size,
        content_id: attachment.content_id,
    }
}

fn event_answer(event: MessageEvent) -> EventAnswer {
    EventAnswer {
        id: ids::compact(event.event_id),
        event_type: event.event_type.name(),
        at: timestamps::iso_milliseconds(event.at),
        recipient: event.recipient,
        smtp_code: event.smtp_code,
        enhanced_code: event.enhanced_code,
        message: event.message,
        mx_host: event.mx_host,
        route: event.route,
        tls: event.tls.map(tls_answer),
    }
}

fn tls_answer(tls: TlsInfo) -> TlsAnswer {
    TlsAnswer {
        used: tls.used,
        version: tls.version,
        cipher: tls.cipher_suite,
        verified: tls.verified,
        policy: tls.policy_applied,
        peer_subject: tls.peer_subject,
        peer_issuer: tls.peer_issuer,
        peer_sha256: tls.peer_sha256,
        policy_errors: tls.policy_errors,
        start_tls_advertised: tls.start_tls_advertised,
        plaintext_fallback: tls.plaintext_fallback,
    }
}
