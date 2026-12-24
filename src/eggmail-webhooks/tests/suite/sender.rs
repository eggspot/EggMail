use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::SystemClock;
use eggmail_http_client::{HeaderMap, HeaderName, HeaderValue};
use eggmail_testkit::{LoopbackHttp, http_response};
use eggmail_webhooks::{
    CallFailure, CallResult, CallTarget, SigningSecret, WebhookCall, WebhookSender, WebhookSenderOptions, sign,
};
use time::macros::datetime;
use uuid::Uuid;

use crate::rig::{OTHER_TENANT, TENANT, endpoint_at, sender_with};

fn sender() -> WebhookSender {
    sender_with(WebhookSenderOptions::default(), Arc::new(SystemClock))
}

async fn call(sender: &WebhookSender, tenant_id: Uuid, url: &str) -> CallResult {
    let secret = SigningSecret::parse("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw").expect("a secret");
    let mut extra_headers = HeaderMap::new();
    extra_headers.insert(HeaderName::from_static("x-inbound"), HeaderValue::from_static("1"));
    extra_headers.insert(HeaderName::from_static("webhook-id"), HeaderValue::from_static("overridden"));
    let endpoint = endpoint_at(tenant_id, url);
    let call = WebhookCall {
        target: CallTarget::Tenant(&endpoint),
        webhook_id: "evt_1",
        payload: Bytes::from_static(b"{}"),
        content_type: HeaderValue::from_static("application/json"),
        extra_headers,
        secrets: &[secret],
        at: datetime!(2026-10-16 08:00 UTC),
    };
    sender.send(call).await
}

#[tokio::test]
async fn the_call_is_signed_and_carries_nothing_about_this_server() {
    let receiver = LoopbackHttp::answering(http_response(200, "thanks\0you")).await;
    let result = call(&sender(), TENANT, &receiver.url("/hook")).await;
    assert_eq!((result.status, result.failure), (Some(200), None));
    assert_eq!(result.response_snippet.as_deref(), Some("thanks you"));
    let received = receiver.calls().remove(0);
    let secret = SigningSecret::parse("whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw").expect("a secret");
    let signature = sign("evt_1", 1_792_137_600, b"{}", &[secret]);
    let mut headers: Vec<(String, String)> =
        received.headers.into_iter().map(|(name, value)| (name.to_ascii_lowercase(), value)).collect();
    headers.sort_unstable();
    let host = receiver.address.to_string();
    let expected = [
        ("content-length", "2"),
        ("content-type", "application/json"),
        ("host", host.as_str()),
        ("user-agent", "EggMail-Webhooks/1.0"),
        ("webhook-id", "evt_1"),
        ("webhook-signature", signature.as_str()),
        ("webhook-timestamp", "1792137600"),
        ("x-inbound", "1"),
    ];
    assert_eq!(headers, expected.map(|(name, value)| (name.to_owned(), value.to_owned())));
    assert_eq!((received.request_line.as_str(), received.body.as_slice()), ("POST /hook HTTP/1.1", b"{}".as_slice()));
}

#[tokio::test]
async fn each_answer_has_its_failure_class_and_metric_reason() {
    let cases = [
        (200, None, None),
        (204, None, None),
        (302, Some("redirect_not_followed"), Some("redirect")),
        (404, Some("http_404"), Some("http_4xx")),
        (410, Some("gone"), Some("gone")),
        (429, Some("throttled"), Some("throttled")),
        (500, Some("http_500"), Some("http_5xx")),
        (502, Some("throttled"), Some("throttled")),
        (503, Some("http_503"), Some("http_5xx")),
        (504, Some("throttled"), Some("throttled")),
        (999, Some("http_999"), Some("other")),
    ];
    let sender = sender();
    for (status, class, reason) in cases {
        let receiver = LoopbackHttp::answering(http_response(status, "")).await;
        let result = call(&sender, TENANT, &receiver.url("/")).await;
        assert_eq!(result.status, Some(status));
        assert_eq!(result.failure.map(|failure| failure.to_string()).as_deref(), class, "{status}");
        assert_eq!(result.failure.map(CallFailure::metric_reason), reason, "{status}");
        assert_eq!(result.response_snippet, None);
    }

    let uncalled = [
        (CallFailure::Timeout, "timeout", "timeout"),
        (CallFailure::ConnectFailed, "connect_failed", "connect_failed"),
        (CallFailure::AddressRefused, "ssrf_blocked", "ssrf_blocked"),
        (CallFailure::Broken, "http_error", "other"),
        (CallFailure::EndpointUnavailable, "endpoint_unavailable", "endpoint_unavailable"),
        (CallFailure::SecretUnreadable, "secret_unreadable", "secret_unreadable"),
    ];
    for (failure, class, reason) in uncalled {
        assert_eq!((failure.to_string().as_str(), failure.metric_reason()), (class, reason));
    }
}

#[tokio::test]
async fn a_redirect_is_not_followed_even_to_an_allowed_address() {
    let target = LoopbackHttp::answering(http_response(200, "")).await;
    for location in [target.url("/"), "http://169.254.169.254/latest/meta-data/".to_owned()] {
        let answer = format!("HTTP/1.1 307 Moved\r\nLocation: {location}\r\nContent-Length: 0\r\n\r\n");
        let receiver = LoopbackHttp::answering(answer).await;
        let result = call(&sender(), TENANT, &receiver.url("/")).await;
        assert_eq!((result.status, result.failure), (Some(307), Some(CallFailure::RedirectNotFollowed)));
        assert_eq!(receiver.call_count(), 1);
    }

    assert_eq!(target.connections(), 0);
}

#[tokio::test]
async fn one_tenants_allowed_networks_do_not_open_a_connection_for_another_tenant() {
    let receiver = LoopbackHttp::answering(http_response(200, "")).await;
    let sender = sender();
    let named = format!("http://hooks.example.test:{}/", receiver.address.port());
    for url in [receiver.url("/"), named] {
        assert_eq!(call(&sender, TENANT, &url).await.failure, None, "{url}");
        let calls = receiver.call_count();
        let refused = call(&sender, OTHER_TENANT, &url).await;
        assert_eq!((refused.status, refused.failure), (None, Some(CallFailure::AddressRefused)), "{url}");
        assert_eq!(receiver.call_count(), calls);
    }

    assert_eq!(receiver.connections(), 2);
}

#[tokio::test]
async fn a_receiver_that_never_answers_is_a_timeout() {
    let receiver = LoopbackHttp::answering_with(|_| None).await;
    let options = WebhookSenderOptions { timeout: Duration::from_millis(200), ..Default::default() };
    let result = call(&sender_with(options, Arc::new(SystemClock)), TENANT, &receiver.url("/")).await;
    assert_eq!((result.status, result.failure), (None, Some(CallFailure::Timeout)));
    assert!(result.duration >= Duration::from_millis(150));
}

#[tokio::test]
async fn an_endless_answer_is_read_no_further_than_the_snippet() {
    let answer = format!("HTTP/1.1 200 OK\r\nContent-Length: 1000000000\r\n\r\n{}", "x".repeat(50_000));
    let receiver = LoopbackHttp::answering(answer).await;
    let result = call(&sender(), TENANT, &receiver.url("/")).await;
    assert_eq!((result.failure, result.response_snippet), (None, Some("x".repeat(1024))));
}

#[tokio::test]
async fn an_answer_whose_body_never_comes_still_counts_by_its_status() {
    let receiver = LoopbackHttp::answering("HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n").await;
    let options = WebhookSenderOptions { timeout: Duration::from_millis(300), ..Default::default() };
    let result = call(&sender_with(options, Arc::new(SystemClock)), TENANT, &receiver.url("/")).await;
    assert_eq!((result.status, result.failure, result.response_snippet), (Some(200), None, None));
}
