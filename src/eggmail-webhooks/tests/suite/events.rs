use std::time::Duration;

use eggmail_core::{EmailAddress, ids};
use eggmail_storage::records::{
    CancelledDelivery, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, MessageSource, TlsInfo, WebhookEventDraft,
};
use eggmail_webhooks::events::{self, InboundActionFailure, ReportedOutcome};
use eggmail_webhooks::message_id_of;
use serde_json::{Value, json};
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

use crate::rig::{TENANT, endpoint_at};

const AT: OffsetDateTime = datetime!(2026-10-14 12:00 UTC);
const MESSAGE: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0001);
const DELIVERY: Uuid = Uuid::from_u128(0x0190_0000_0000_7000_8000_0000_0000_0002);
const OUTCOMES: [(DeliveryOutcome, Option<&str>); 8] = [
    (DeliveryOutcome::Delivered, Some("message.delivered")),
    (DeliveryOutcome::Deferred { next_attempt_at: AT }, Some("message.deferred")),
    (DeliveryOutcome::Failed, Some("message.bounced")),
    (DeliveryOutcome::Expired, Some("message.expired")),
    (DeliveryOutcome::Suppressed, Some("message.suppressed")),
    (DeliveryOutcome::Held { next_attempt_at: AT }, None),
    (DeliveryOutcome::Cancelled, None),
    (DeliveryOutcome::AbortedBySwitch, None),
];

fn address(text: &str) -> EmailAddress {
    EmailAddress::parse(text, false).expect("an address")
}

fn delivery() -> ClaimedDelivery {
    ClaimedDelivery {
        delivery_id: DELIVERY,
        message_id: MESSAGE,
        tenant_id: TENANT,
        envelope_from: address("s@example.org"),
        recipient: address("r@dest.example"),
        recipient_domain: "dest.example".to_owned(),
        attempt: 2,
        created_at: AT,
        expires_at: AT + Duration::from_secs(5 * 86_400),
        lease_until: AT + Duration::from_secs(300),
        last_error: None,
        possible_duplicate: false,
        sending_domain: None,
        source: MessageSource::Api,
        headers_utf8: false,
    }
}

fn payload_of(event: &WebhookEventDraft) -> Value {
    let payload: Value = serde_json::from_str(&event.payload_json).expect("JSON");
    assert_eq!(payload["id"], format!("evt_{}", ids::compact(event.event_id)));
    assert_eq!(payload["type"], event.event_type);
    assert_eq!(payload["timestamp"], "2026-10-14T12:00:00.000Z");
    assert_eq!(ids::timestamp(event.event_id), Some(AT));
    payload["data"].clone()
}

#[test]
fn a_delivery_attempt_is_told_with_everything_known_about_it() {
    let attempt = DeliveryAttempt {
        smtp_code: Some(250),
        enhanced_code: Some("2.0.0".to_owned()),
        message: Some("queued \"ok\"".to_owned()),
        mx_host: Some("mx.dest.example".to_owned()),
        tls: Some(TlsInfo {
            used: true,
            version: Some("TLSv1.3".to_owned()),
            cipher_suite: Some("TLS_AES_128_GCM_SHA256".to_owned()),
            verified: true,
            ..TlsInfo::default()
        }),
        possible_duplicate: true,
        ..DeliveryAttempt::new(DELIVERY, DeliveryOutcome::Delivered, AT)
    };
    let event = events::for_attempt(&delivery(), &attempt).expect("an event");
    assert_eq!(event.event_type, "message.delivered");
    let expected = json!({
        "message_id": ids::compact(MESSAGE),
        "delivery_id": ids::compact(DELIVERY),
        "from": "s@example.org",
        "recipient": "r@dest.example",
        "attempt": 3,
        "smtp_code": 250,
        "enhanced_code": "2.0.0",
        "response": "queued \"ok\"",
        "mx_host": "mx.dest.example",
        "possible_duplicate": true,
        "tls": { "used": true, "version": "TLSv1.3", "cipher": "TLS_AES_128_GCM_SHA256", "verified": true },
    });
    assert_eq!(payload_of(&event), expected);
    assert_eq!(message_id_of(&event.payload_json), Some(MESSAGE));
}

#[test]
fn only_outcomes_the_customer_sees_have_an_event() {
    for (outcome, event_type) in OUTCOMES {
        let event = events::for_attempt(&delivery(), &DeliveryAttempt::new(DELIVERY, outcome, AT));
        assert_eq!(event.as_ref().map(|event| event.event_type.as_str()), event_type, "{outcome:?}");
        if let Some(event) = event {
            assert!(events::MESSAGE_EVENT_TYPES.contains(&event.event_type.as_str()));
            let is_deferred = matches!(outcome, DeliveryOutcome::Deferred { .. });
            assert_eq!(payload_of(&event).get("next_attempt_at").is_some(), is_deferred);
        }
    }
}

#[test]
fn a_cancellation_has_the_shape_of_the_other_message_events() {
    let cancelled = CancelledDelivery {
        delivery_id: DELIVERY,
        message_id: MESSAGE,
        tenant_id: TENANT,
        envelope_from: "s@example.com".to_owned(),
        recipient: "r@dest.example".to_owned(),
        attempt: 2,
        possible_duplicate: true,
        at: AT,
    };
    let event = events::for_cancelled(&cancelled);
    assert_eq!(event.event_type, "message.cancelled");
    let mut expected = json!({
        "message_id": ids::compact(MESSAGE),
        "delivery_id": ids::compact(DELIVERY),
        "from": "s@example.com",
        "recipient": "r@dest.example",
        "attempt": 2,
        "possible_duplicate": true,
    });
    assert_eq!(payload_of(&event), expected);
    let event = events::for_cancelled(&CancelledDelivery { possible_duplicate: false, ..cancelled });
    expected.as_object_mut().expect("an object").remove("possible_duplicate");
    assert_eq!(payload_of(&event), expected);
}

#[test]
fn a_disabled_endpoint_is_told_with_its_reason() {
    let endpoint = endpoint_at(TENANT, "https://hooks.example.com/x");
    let event = events::endpoint_disabled(&endpoint, "off", AT);
    let expected =
        json!({ "endpoint_id": ids::compact(endpoint.id), "url": "https://hooks.example.com/x", "reason": "off" });
    assert_eq!((event.event_type.as_str(), payload_of(&event)), ("webhook.endpoint.disabled", expected));
}

#[test]
fn a_failed_inbound_action_names_its_route_and_what_was_held_back() {
    let failure = InboundActionFailure {
        inbound_id: MESSAGE,
        route_id: None,
        action: "webhook",
        error: "timeout",
        attempts: 8,
        suppressed_events: 0,
    };
    let expected = json!({
        "inbound_id": ids::compact(MESSAGE),
        "route_id": null,
        "action": "webhook",
        "error": "timeout",
        "attempts": 8,
    });
    let event = events::inbound_action_failed(&failure, AT);
    assert_eq!((event.event_type.as_str(), payload_of(&event)), (events::INBOUND_EVENT_TYPES[0], expected));
    let failure = InboundActionFailure { route_id: Some(DELIVERY), suppressed_events: 4, ..failure };
    let data = payload_of(&events::inbound_action_failed(&failure, AT));
    assert_eq!((&data["route_id"], &data["suppressed"]), (&json!(ids::compact(DELIVERY)), &json!(4)));
}

#[test]
fn an_outcome_reported_by_mail_keeps_unknown_values_as_null() {
    let reported = ReportedOutcome { recipient: Some("r@dest.example"), ..ReportedOutcome::default() };
    let event = events::for_reported_outcome(events::COMPLAINED, &reported, AT);
    let expected = json!({
        "message_id": null,
        "recipient": "r@dest.example",
        "original_message_id": null,
        "enhanced_code": null,
        "response": null,
        "feedback_type": null,
        "asynchronous": true,
    });
    assert_eq!((event.event_type.as_str(), payload_of(&event)), ("message.complained", expected));
}

#[test]
fn a_payload_without_a_message_of_ours_has_no_message_id() {
    let payloads = [
        r#"{"type":"webhook.endpoint.disabled","data":{"endpoint_id":"abc"}}"#,
        r#"{"data":{"original_message_id":"<1@example.org>"}}"#,
        r#"{"data":{"message_id":"not-a-guid-not-a-guid-not-a-guid-xx"}}"#,
        r#"{"data":{"message_id":"abc"}}"#,
        "{\"data\":{\"message_id\":\"0000000000000000000000000000000\u{e9}\"}}",
        "",
    ];
    for payload in payloads {
        assert_eq!(message_id_of(payload), None, "{payload}");
    }
}
