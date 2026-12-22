use eggmail_core::ids;
use eggmail_core::message_trace::{MessageTracer, Span, SpanKind, SpanStatus, WEBHOOK_DELIVER_SPAN};
use eggmail_storage::records::WebhookOutboxItem;
use uuid::Uuid;

use crate::call::CallResult;

const MESSAGE_ID_KEY: &str = "\"message_id\":\"";
const COMPACT_ID_LENGTH: usize = 32;

pub fn message_id_of(payload_json: &str) -> Option<Uuid> {
    let (_, rest) = payload_json.split_once(MESSAGE_ID_KEY)?;
    let id = rest.get(..COMPACT_ID_LENGTH)?;
    Uuid::try_parse(id).ok()
}

pub(crate) fn start_span(tracer: &MessageTracer, item: &WebhookOutboxItem) -> Option<Span> {
    if !tracer.is_enabled() {
        return None;
    }

    let mut span = match message_id_of(&item.payload_json) {
        Some(message_id) => tracer.start(WEBHOOK_DELIVER_SPAN, message_id, SpanKind::Client),
        None => tracer.start_unattached(WEBHOOK_DELIVER_SPAN, SpanKind::Client),
    }?;
    span.set_tag("mta.webhook.event_type", item.event_type.as_str());
    span.set_tag("mta.webhook.attempt", item.attempt + 1);
    span.set_tag("mta.tenant.id", ids::compact(item.tenant_id));
    Some(span)
}

pub(crate) fn finish_span(span: Option<Span>, result: &CallResult) {
    let Some(mut span) = span else {
        return;
    };
    if let Some(status) = result.status {
        span.set_tag("http.response.status_code", i64::from(status));
    }

    if let Some(failure) = result.failure {
        let failure = failure.to_string();
        span.set_tag("mta.webhook.error", failure.as_str());
        span.set_status(SpanStatus::Error(failure));
    }
}
