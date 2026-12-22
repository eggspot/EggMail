use eggmail_core::ids;
use eggmail_core::message_trace::{
    DELIVERY_ATTEMPT_SPAN, MessageTracer, QUEUE_WAIT_SPAN, Span, SpanKind, SpanStatus,
};
use eggmail_storage::records::{ClaimedDelivery, DeliveryAttempt, DeliveryOutcome};

use crate::metrics::outcome_name;

pub(crate) fn start_attempt(tracer: &MessageTracer, group: &[ClaimedDelivery]) -> Option<Span> {
    let first = group.first()?;
    if first.attempt == 0 {
        drop(tracer.start_at(QUEUE_WAIT_SPAN, first.message_id, SpanKind::Internal, Some(first.created_at)));
    }

    let mut span = tracer.start(DELIVERY_ATTEMPT_SPAN, first.message_id, SpanKind::Internal)?;
    span.set_tag("mta.tenant.id", ids::compact(first.tenant_id));
    span.set_tag("mta.delivery.attempt", first.attempt + 1);
    span.set_tag("mta.delivery.recipients", i64::try_from(group.len()).unwrap_or(i64::MAX));
    span.set_tag("mta.recipient.domain", first.recipient_domain.as_str());
    span.set_tag("mta.delivery.source", first.source.name());
    Some(span)
}

pub(crate) fn add_result(span: &mut Span, attempt: &DeliveryAttempt) {
    span.set_tag("mta.delivery.outcome", outcome_name(attempt.outcome));
    if let Some(code) = attempt.smtp_code {
        span.set_tag("mta.smtp.code", i64::from(code));
    }

    if let Some(enhanced_code) = &attempt.enhanced_code {
        span.set_tag("mta.smtp.enhanced_code", enhanced_code.as_str());
    }

    if let Some(mx_host) = &attempt.mx_host {
        span.set_tag("mta.mx.host", mx_host.as_str());
    }

    if let Some(tls) = &attempt.tls {
        span.set_tag("mta.tls.used", tls.used);
    }

    if attempt.outcome == DeliveryOutcome::Failed {
        span.set_status(SpanStatus::Error(failure_code(attempt)));
    }
}

fn failure_code(attempt: &DeliveryAttempt) -> String {
    match (&attempt.enhanced_code, attempt.smtp_code) {
        (Some(enhanced_code), _) => enhanced_code.clone(),
        (None, Some(code)) => format!("smtp {code}"),
        (None, None) => "failed".to_owned(),
    }
}
