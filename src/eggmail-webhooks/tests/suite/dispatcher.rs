use std::collections::HashSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use eggmail_core::message_trace::{SpanKind, SpanStatus, TagValue, WEBHOOK_DELIVER_SPAN, root_context_of};
use eggmail_core::{Clock, SecretError, SecretProtector, SecretPurpose, ids};
use eggmail_storage::records::{WebhookEndpoint, WebhookEventDraft};
use eggmail_storage::stores::webhooks::PLATFORM_ENDPOINT_ID;
use eggmail_testkit::{LoopbackHttp, RecordedSpans, http_response, tag_of};
use eggmail_webhooks::events::DOMAIN_STATUS_CHANGED;
use eggmail_webhooks::{PlatformEndpoint, SigningSecret, WebhookOptions, WebhookSenderOptions, sign};

use crate::rig::{DELIVERED, NOW, OTHER_TENANT, Rig, RigOptions, TENANT};

const PATIENCE: Duration = Duration::from_secs(60);
const PLATFORM_SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";

fn seconds(count: u64) -> Duration {
    Duration::from_secs(count)
}

#[tokio::test]
async fn a_delivered_event_is_recorded_and_not_sent_again() {
    let rig = Rig::start(http_response(200, "answer"), RigOptions::default()).await;
    let event_id = rig.add_event_for(TENANT, r#"{"data":{}}"#).await;
    assert_eq!(rig.deliver().await, 1);
    assert_eq!(rig.deliver().await, 0);
    let attempt = rig.last_attempt().await;
    assert_eq!((attempt.status_code, attempt.error_class, attempt.at), (Some(200), None, NOW));
    assert_eq!((attempt.response_snippet.as_deref(), attempt.event_type.as_deref()), (Some("answer"), Some(DELIVERED)));
    let received = rig.receiver.calls();
    assert_eq!(received.len(), 1);
    assert_eq!(received[0].header("webhook-id"), Some(format!("evt_{}", ids::compact(event_id)).as_str()));
    assert_eq!(received[0].header("content-type"), Some("application/json; charset=utf-8"));
    assert_eq!(received[0].body, br#"{"data":{}}"#);
}

#[tokio::test]
async fn failures_are_retried_after_each_delay_until_the_last_one() {
    let options = WebhookOptions { retry_delays: vec![seconds(5), seconds(300)], ..Default::default() };
    let rig = Rig::start(http_response(500, ""), RigOptions { options, ..Default::default() }).await;
    rig.add_event().await;
    assert_eq!(rig.deliver().await, 1);
    for delay in [5, 300] {
        rig.clock.advance(seconds(delay - 1));
        assert_eq!(rig.deliver().await, 0, "{delay}");
        rig.clock.advance(seconds(1));
        assert_eq!(rig.deliver().await, 1, "{delay}");
    }

    rig.clock.advance(seconds(86_400));
    assert_eq!(rig.deliver().await, 0);
    assert_eq!(rig.attempts_to(&rig.endpoint).await.len(), 3);
    assert_eq!(rig.stored_endpoint().await.failing_since, Some(NOW));
}

#[tokio::test]
async fn a_receiver_that_asks_to_slow_down_is_given_more_time() {
    let rig = Rig::start(http_response(429, ""), RigOptions::default()).await;
    rig.add_event().await;
    rig.deliver().await;
    rig.clock.advance(seconds(64));
    assert_eq!(rig.deliver().await, 0);
    rig.clock.advance(seconds(1));
    assert_eq!(rig.deliver().await, 1);
}

#[tokio::test]
async fn a_success_ends_the_failing_streak() {
    let is_up = Arc::new(AtomicBool::new(false));
    let answers = Arc::clone(&is_up);
    let receiver = LoopbackHttp::answering_with(move |_| {
        Some(http_response(if answers.load(Ordering::SeqCst) { 200 } else { 500 }, ""))
    });
    let rig = Rig::start_with(receiver.await, RigOptions::default()).await;
    rig.add_event().await;
    rig.deliver().await;
    assert_eq!(rig.stored_endpoint().await.failing_since, Some(NOW));
    is_up.store(true, Ordering::SeqCst);
    rig.clock.advance(seconds(5));
    assert_eq!(rig.deliver().await, 1);
    assert_eq!(rig.stored_endpoint().await.failing_since, None);
}

#[tokio::test]
async fn a_receiver_that_is_gone_disables_the_endpoint() {
    let rig = Rig::start(http_response(410, ""), RigOptions::default()).await;
    rig.add_event().await;
    rig.deliver().await;
    let endpoint = rig.stored_endpoint().await;
    let reason = Some("The receiver answered 410 Gone");
    assert_eq!((endpoint.enabled, endpoint.disabled_reason.as_deref()), (false, reason));
    rig.clock.advance(seconds(86_400));
    assert_eq!(rig.deliver().await, 0);
}

#[tokio::test]
async fn an_event_for_an_endpoint_that_was_switched_off_is_given_up() {
    let rig = Rig::start(http_response(200, ""), RigOptions::default()).await;
    rig.add_event().await;
    let disabled = WebhookEndpoint { enabled: false, ..rig.endpoint.clone() };
    rig.storage.config.upsert_webhook_endpoint(&disabled).await.expect("the endpoint is saved");
    rig.deliver().await;
    assert_eq!(rig.last_attempt().await.error_class.as_deref(), Some("endpoint_unavailable"));
    assert_eq!(rig.receiver.connections(), 0);
}

struct BrokenSecrets(SecretError);

impl SecretProtector for BrokenSecrets {
    fn protect(&self, _plaintext: &[u8], _purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        Err(self.0)
    }

    fn unprotect(&self, _protected: &[u8], _purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        Err(self.0)
    }
}

#[tokio::test]
async fn an_event_that_cannot_be_signed_waits_only_when_the_key_may_come_back() {
    for (error, is_retried) in
        [(SecretError::Damaged, false), (SecretError::UnknownKey, false), (SecretError::Unavailable, true)]
    {
        let secrets = Some(Arc::new(BrokenSecrets(error)) as Arc<dyn SecretProtector>);
        let rig = Rig::start(http_response(200, ""), RigOptions { secrets, ..Default::default() }).await;
        rig.add_event().await;
        rig.deliver().await;
        assert_eq!(rig.last_attempt().await.error_class.as_deref(), Some("secret_unreadable"), "{error:?}");
        assert_eq!((rig.receiver.connections(), rig.log.entries().len()), (0, 1));
        assert_eq!(rig.stored_endpoint().await.failing_since, None);
        rig.clock.advance(seconds(5));
        assert_eq!(rig.deliver().await, usize::from(is_retried), "{error:?}");
    }
}

#[tokio::test]
async fn an_endpoint_on_an_internal_address_is_refused_unless_its_tenant_allows_it() {
    let rig = Rig::start(http_response(200, ""), RigOptions::default()).await;
    let foreign = rig.add_endpoint(OTHER_TENANT, &rig.receiver.url("/hook")).await;
    rig.add_event_for(OTHER_TENANT, "{}").await;
    rig.deliver().await;
    let attempt = rig.attempts_to(&foreign).await.remove(0);
    assert_eq!((attempt.error_class.as_deref(), attempt.status_code), (Some("ssrf_blocked"), None));
    assert_eq!(rig.receiver.connections(), 0);
    rig.add_event().await;
    rig.deliver().await;
    assert_eq!(rig.last_attempt().await.error_class, None);
}

#[tokio::test]
async fn an_endpoint_never_has_more_calls_at_once_than_its_limit() {
    let options = WebhookOptions { max_calls_per_endpoint: 2, ..Default::default() };
    let sender = WebhookSenderOptions { timeout: Duration::from_millis(500), ..Default::default() };
    let silent = LoopbackHttp::answering_with(|_| None).await;
    let rig = Rig::start_with(silent, RigOptions { options, sender, ..Default::default() }).await;
    for _ in 0..5 {
        rig.add_event().await;
    }

    let dispatcher = Arc::clone(&rig.dispatcher);
    let delivering = tokio::spawn(async move { dispatcher.deliver_due().await.expect("delivered") });
    tokio::time::sleep(Duration::from_millis(250)).await;
    assert!(rig.receiver.connections() <= 2);
    assert_eq!(delivering.await.expect("finished"), 5);
    assert_eq!(rig.receiver.connections(), 5);
    assert_eq!(rig.attempts_to(&rig.endpoint).await.len(), 5);
}

#[tokio::test]
async fn a_slow_receiver_does_not_hold_up_the_others() {
    let silent = LoopbackHttp::answering_with(|_| None).await;
    let options = WebhookOptions { max_calls: 6, poll_interval: Duration::from_millis(5), ..Default::default() };
    let rig = Rig::start_with(silent, RigOptions { options, ..Default::default() }).await;
    for _ in 0..20 {
        rig.add_event().await;
    }

    let quick = LoopbackHttp::answering(http_response(200, "")).await;
    rig.add_endpoint(TENANT, &quick.url("/")).await;
    for _ in 0..20 {
        rig.add_event().await;
    }

    let running = tokio::spawn(Arc::clone(&rig.dispatcher).run());
    let all_arrive = async {
        while quick.call_count() < 20 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    tokio::time::timeout(PATIENCE, all_arrive).await.expect("the quick receiver gets its events");
    assert!(rig.receiver.connections() <= 4);
    running.abort();
}

#[tokio::test]
async fn a_running_dispatcher_picks_up_events_as_they_come() {
    let options = WebhookOptions { poll_interval: Duration::from_millis(5), ..Default::default() };
    let rig = Rig::start(http_response(200, ""), RigOptions { options, ..Default::default() }).await;
    let running = tokio::spawn(Arc::clone(&rig.dispatcher).run());
    for expected in 1..=3 {
        rig.add_event().await;
        let arrives = async {
            while rig.receiver.call_count() < expected {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(PATIENCE, arrives).await.expect("the event arrives");
    }

    running.abort();
}

#[tokio::test]
async fn two_dispatchers_never_share_an_owner() {
    let mut owners = HashSet::new();
    for _ in 0..20 {
        let rig = Rig::start(http_response(200, ""), RigOptions::default()).await;
        owners.insert(rig.dispatcher.owner().to_owned());
    }

    assert_eq!(owners.len(), 20);
}

#[tokio::test]
async fn the_span_of_a_call_joins_the_trace_of_the_message_named_in_the_payload() {
    let spans = RecordedSpans::default();
    let rig =
        Rig::start(http_response(200, ""), RigOptions { tracer: Some(spans.tracer()), ..Default::default() }).await;
    let message_id = ids::new_id_at(rig.clock.now());
    let payload = format!(r#"{{"data":{{"message_id":"{}"}}}}"#, ids::compact(message_id));
    rig.add_event_for(TENANT, &payload).await;
    rig.deliver().await;
    let recorded = spans.all();
    assert_eq!(recorded.len(), 1);
    let (span, root) = (&recorded[0], root_context_of(message_id));
    assert_eq!((span.name, span.kind), (WEBHOOK_DELIVER_SPAN, SpanKind::Client));
    assert_eq!((span.trace_id, span.parent_span_id), (root.trace_id, Some(root.span_id)));
    assert_eq!(span.status, SpanStatus::Unset);
    let tags = [
        ("mta.webhook.event_type", TagValue::from(DELIVERED)),
        ("mta.webhook.attempt", TagValue::from(1)),
        ("mta.tenant.id", TagValue::from(ids::compact(TENANT))),
        ("http.response.status_code", TagValue::from(200)),
    ];
    for (name, value) in tags {
        assert_eq!(tag_of(span, name), Some(&value), "{name}");
    }
}

#[tokio::test]
async fn a_failed_call_marks_its_span_and_an_event_without_a_message_starts_its_own_trace() {
    let spans = RecordedSpans::default();
    let rig =
        Rig::start(http_response(500, ""), RigOptions { tracer: Some(spans.tracer()), ..Default::default() }).await;
    rig.add_event().await;
    rig.deliver().await;
    let span = spans.all().remove(0);
    assert_eq!(span.status, SpanStatus::Error("http_500".to_owned()));
    assert_eq!(tag_of(&span, "mta.webhook.error"), Some(&TagValue::from("http_500")));
    assert_eq!(span.parent_span_id, None);
}

async fn rig_with_a_platform(status: u16) -> (Rig, LoopbackHttp) {
    let platform = LoopbackHttp::answering(http_response(status, "")).await;
    let secret = SigningSecret::parse(PLATFORM_SECRET).expect("a secret");
    let endpoint = PlatformEndpoint { url: platform.url("/events"), secret };
    let options = RigOptions { platform: Some(endpoint), ..RigOptions::default() };
    (Rig::start(http_response(200, ""), options).await, platform)
}

async fn add_platform_event(rig: &Rig) -> WebhookEventDraft {
    let event = WebhookEventDraft {
        event_id: ids::new_id(),
        event_type: DOMAIN_STATUS_CHANGED.to_owned(),
        payload_json: r#"{"data":{}}"#.to_owned(),
    };
    rig.storage.webhooks.enqueue_for_platform(OTHER_TENANT, &event, rig.clock.now()).await.expect("queued");
    event
}

#[tokio::test]
async fn an_event_for_the_platform_goes_to_its_private_address_with_its_signature() {
    let (rig, platform) = rig_with_a_platform(200).await;
    let event = add_platform_event(&rig).await;
    assert_eq!(rig.deliver().await, 1);
    let received = platform.calls().remove(0);
    let webhook_id = format!("evt_{}", ids::compact(event.event_id));
    let secret = SigningSecret::parse(PLATFORM_SECRET).expect("a secret");
    let signature = sign(&webhook_id, NOW.unix_timestamp(), event.payload_json.as_bytes(), &[secret]);
    assert_eq!(received.request_line, "POST /events HTTP/1.1");
    assert_eq!(received.header("webhook-id"), Some(webhook_id.as_str()));
    assert_eq!(received.header("webhook-signature"), Some(signature.as_str()));
    assert_eq!(received.body, event.payload_json.as_bytes());
    assert_eq!(rig.receiver.connections(), 0);
}

#[tokio::test]
async fn a_platform_that_refuses_events_is_asked_again_and_never_switched_off() {
    let (rig, platform) = rig_with_a_platform(410).await;
    add_platform_event(&rig).await;
    assert_eq!(rig.deliver().await, 1);
    rig.clock.advance(seconds(5));
    assert_eq!(rig.deliver().await, 1);
    add_platform_event(&rig).await;
    assert_eq!(rig.deliver().await, 1);
    assert_eq!(platform.call_count(), 3);
}

#[tokio::test]
async fn an_event_for_a_platform_that_is_no_longer_configured_is_given_up() {
    let rig = Rig::start(http_response(200, ""), RigOptions::default()).await;
    add_platform_event(&rig).await;
    assert_eq!(rig.deliver().await, 1);
    let attempts = rig.storage.webhooks.attempts(OTHER_TENANT, PLATFORM_ENDPOINT_ID, 10).await.expect("readable");
    assert_eq!(attempts[0].error_class.as_deref(), Some("endpoint_unavailable"));
    rig.clock.advance(seconds(86_400));
    assert_eq!(rig.deliver().await, 0);
}
