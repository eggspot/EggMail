use std::error::Error;
use std::sync::Arc;

use eggmail_core::message_trace::{
    DELIVERY_ATTEMPT_SPAN, FinishedSpan, QUEUE_WAIT_SPAN, SpanStatus, TagValue, root_context_of,
};
use eggmail_core::{LogLevel, MtaLog, ids};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{MessageEventType, WebhookEndpoint, WebhookOutboxItem};
use eggmail_testkit::{RecordedLog, RecordedSpans, tag_of};
use eggmail_webhooks::events;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::rig::{MINUTE, RECIPIENT, Rig, RigOptions, TENANT, eventually};

pub(crate) async fn add_endpoint(rig: &Rig, event_type: &str) -> Uuid {
    let endpoint = WebhookEndpoint {
        id: ids::new_id(),
        tenant_id: TENANT,
        url: "https://hooks.example.com/x".to_owned(),
        secret_protected: vec![1, 2, 3],
        event_types: vec![event_type.to_owned()],
        enabled: true,
        disabled_reason: None,
        disabled_at: None,
        created_at: OffsetDateTime::now_utc(),
        failing_since: None,
    };
    rig.config().upsert_webhook_endpoint(&endpoint).await.expect("the endpoint is saved");
    endpoint.id
}

async fn queued_events(rig: &Rig) -> Vec<WebhookOutboxItem> {
    let due = OffsetDateTime::now_utc() + MINUTE;
    rig.storage().webhooks.claim("test", 100, due, MINUTE).await.expect("the outbox is readable")
}

#[tokio::test]
async fn an_event_is_queued_only_for_an_endpoint_that_wants_it() {
    let rig = Rig::start(RigOptions::default()).await;
    rig.deliver_to(&["a@dest.example"]).await;
    assert!(queued_events(&rig).await.is_empty());

    add_endpoint(&rig, events::BOUNCED).await;
    rig.deliver_to(&["b@dest.example"]).await;
    assert!(queued_events(&rig).await.is_empty());

    add_endpoint(&rig, "*").await;
    rig.deliver_to(&["c@dest.example"]).await;
    let queued = queued_events(&rig).await;
    assert_eq!(queued.iter().map(|event| event.event_type.as_str()).collect::<Vec<_>>(), [events::DELIVERED]);
    let payload = &queued[0].payload_json;
    assert!(payload.contains(r#""type":"message.delivered""#), "{payload}");
    assert!(payload.contains(r#""recipient":"c@dest.example""#), "{payload}");
}

#[derive(Default)]
struct WarningsOnly(RecordedLog);

impl MtaLog for WarningsOnly {
    fn is_enabled(&self, level: LogLevel) -> bool {
        level >= LogLevel::Warning
    }

    fn write(&self, level: LogLevel, source: &str, message: &str, error: Option<&(dyn Error + 'static)>) {
        self.0.write(level, source, message, error);
    }
}

#[tokio::test]
async fn each_step_is_logged_at_debug_level_and_nothing_is_written_when_that_is_off() {
    let detailed = Arc::new(RecordedLog::default());
    let rig = Rig::start(RigOptions { log: detailed.clone(), ..RigOptions::default() }).await;
    rig.deliver_to(&[RECIPIENT]).await;
    for step in ["connect mx.dest.example [127.0.0.1]", "sent via mx.dest.example: delivered=true", ": recorded"] {
        let is_logged = async || detailed.at(LogLevel::Debug).iter().any(|entry| entry.message.contains(step));
        eventually(step, is_logged).await;
    }

    let quiet = Arc::new(WarningsOnly::default());
    let rig = Rig::start(RigOptions { log: quiet.clone(), ..RigOptions::default() }).await;
    rig.deliver_to(&[RECIPIENT]).await;
    eventually("finished", async || rig.engine.pending_groups() == 0).await;
    assert!(quiet.0.entries().is_empty(), "{:?}", quiet.0.entries());
}

async fn traced_attempt(rig: &Rig, spans: &RecordedSpans, recipient: &str) -> (Uuid, FinishedSpan) {
    let message_id = rig.send_to(&[recipient]).await;
    let attempts_of_message = || {
        let mut spans = spans.all();
        spans.retain(|span| span.name == DELIVERY_ATTEMPT_SPAN && span.trace_id == *message_id.as_bytes());
        spans
    };
    eventually("the attempt is traced", async || !attempts_of_message().is_empty()).await;
    let mut attempts = attempts_of_message();
    assert_eq!(attempts.len(), 1);
    (message_id, attempts.remove(0))
}

#[tokio::test]
async fn the_wait_and_the_attempt_are_spans_in_the_trace_of_the_message() {
    let spans = RecordedSpans::default();
    let rig = Rig::start(RigOptions { tracer: spans.tracer(), ..RigOptions::default() }).await;
    let (message_id, attempt) = traced_attempt(&rig, &spans, RECIPIENT).await;
    let root = root_context_of(message_id).span_id;
    let waits: Vec<_> = spans.all().into_iter().filter(|span| span.name == QUEUE_WAIT_SPAN).collect();
    assert_eq!(waits.iter().map(|span| span.parent_span_id).collect::<Vec<_>>(), [Some(root)]);
    assert_eq!(attempt.parent_span_id, Some(root));
    let expected = [
        ("mta.delivery.attempt", TagValue::Integer(1)),
        ("mta.recipient.domain", TagValue::Text("dest.example".to_owned())),
        ("mta.delivery.outcome", TagValue::Text("delivered".to_owned())),
        ("mta.smtp.code", TagValue::Integer(250)),
    ];
    for (name, value) in expected {
        assert_eq!(tag_of(&attempt, name), Some(&value), "{name}");
    }

    assert!(!matches!(attempt.status, SpanStatus::Error(_)));
}

#[tokio::test]
async fn a_permanent_failure_is_an_error_in_the_trace_that_carries_codes_and_not_the_text_of_the_reply() {
    let spans = RecordedSpans::default();
    let rig = Rig::start(RigOptions { tracer: spans.tracer(), ..RigOptions::default() }).await;
    rig.remote.answer_recipients(|_| Some(Reply::new(550, Some("5.1.1"), "No such user")));
    let (message_id, attempt) = traced_attempt(&rig, &spans, "gone@dest.example").await;
    rig.event(message_id, MessageEventType::Bounced).await;
    assert_eq!(attempt.status, SpanStatus::Error("5.1.1".to_owned()));
    assert_eq!(tag_of(&attempt, "mta.delivery.outcome"), Some(&TagValue::Text("failed".to_owned())));
    assert!(!format!("{:?}", attempt.tags).contains("No such user"));
}
