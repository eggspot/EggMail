use eggmail_core::ids;
use eggmail_server::inbound::actions::webhook_payload::{
    MAX_ATTACHMENTS, PayloadLimits, header_value, json, webhook_id,
};
use eggmail_storage::records::{
    InboundActionKind, InboundActionState, InboundAuthResults, InboundDmarcDisposition, InboundMessage,
};
use serde_json::Value;
use uuid::uuid;

use crate::inbound_rig::CLIENT;
use crate::stores::START;

fn received(raw: &str) -> InboundMessage {
    InboundMessage {
        id: ids::new_id(),
        tenant_id: ids::new_id(),
        domain_id: ids::new_id(),
        domain: "example.com".to_owned(),
        received_at: START,
        remote_address: CLIENT.to_owned(),
        helo: None,
        tls_used: false,
        envelope_from: String::new(),
        envelope_to: "support@example.com".to_owned(),
        subject: Some("recorded".to_owned()),
        size: i64::try_from(raw.len()).expect("a small message"),
        auth: InboundAuthResults::NOT_CHECKED,
        disposition: InboundDmarcDisposition::Flagged,
        route_id: None,
        action_kind: InboundActionKind::Webhook,
        action_state: InboundActionState::Pending,
        action_attempts: 1,
        action_next_attempt_at: None,
        action_finished_at: None,
        action_last_error: None,
        action_note: None,
        forward_message_id: None,
        has_raw: true,
        retry_generation: 0,
    }
}

fn limits(max_payload_bytes: usize) -> PayloadLimits<'static> {
    PayloadLimits { max_text_bytes: 1024 * 1024, max_payload_bytes, api_base_url: None }
}

fn payload_of(raw: &str, max_payload_bytes: usize) -> (usize, Value) {
    let json = json(&received(raw), raw.as_bytes(), "evt_x", limits(max_payload_bytes));
    let event: Value = serde_json::from_slice(&json).expect("valid JSON");
    (json.len(), event["data"].clone())
}

fn text_and_html(characters: usize) -> String {
    let long = "ü".repeat(characters);
    format!(
        "From: a@sender.test\r\nSubject: s\r\nMIME-Version: 1.0\r\n\
         Content-Type: multipart/alternative; boundary=\"b\"\r\n\r\n\
         --b\r\nContent-Type: text/plain; charset=utf-8\r\n\r\n{long}\r\n\
         --b\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>{long}</p>\r\n--b--\r\n"
    )
}

#[test]
fn the_id_repeats_for_automatic_retries_and_changes_for_a_manual_one() {
    let id = uuid!("018f0000-0000-7000-8000-000000000001");
    assert_eq!(webhook_id(id, 0), "evt_018f0000000070008000000000000001");
    assert_eq!(webhook_id(id, 3), "evt_018f0000000070008000000000000001-3");
}

#[test]
fn header_values_are_percent_encoded_ascii() {
    let cases = [
        ("alice@sender.test", "alice@sender.test"),
        ("a b", "a%20b"),
        ("x\r\nEvil: 1", "x%0D%0AEvil:%201"),
        ("bü@x.test", "b%C3%BC@x.test"),
        ("100%", "100%25"),
        ("<a>\"q\"", "%3Ca%3E%22q%22"),
        ("", ""),
    ];
    for (value, expected) in cases {
        assert_eq!(header_value(value), expected, "{value:?}");
    }

    assert_eq!(header_value(&"ü".repeat(5000)).len(), 6 * 1024);
}

#[test]
fn the_whole_payload_is_capped_and_the_html_goes_before_the_text() {
    let raw = text_and_html(100_000);
    let cases = [(1024 * 1024, true, true), (300_000, true, false), (100_000, false, false)];
    for (max_payload_bytes, has_text, has_html) in cases {
        let (length, data) = payload_of(&raw, max_payload_bytes);
        let content = &data["message"];
        assert!(length <= max_payload_bytes, "{length} bytes, {max_payload_bytes} allowed");
        let found = (content["text"].is_string(), content["html"].is_string());
        assert_eq!(found, (has_text, has_html), "{max_payload_bytes}");
        assert_eq!(content["truncated"], !(has_text && has_html), "{max_payload_bytes}");
    }
}

#[test]
fn at_most_200_attachments_are_listed() {
    let part = |number: usize| {
        format!(
            "--b\r\nContent-Type: application/octet-stream\r\n\
             Content-Disposition: attachment; filename=\"f{number}.bin\"\r\n\r\nx\r\n"
        )
    };
    let parts: String = (0..250).map(part).collect();
    let head = "From: a@sender.test\r\nMIME-Version: 1.0\r\nContent-Type: multipart/mixed; boundary=\"b\"\r\n\r\n";
    let (_, data) = payload_of(&format!("{head}{parts}--b--\r\n"), 1024 * 1024);
    let attachments = data["attachments"].as_array().expect("a list");
    assert_eq!(attachments.len(), MAX_ATTACHMENTS);
    assert_eq!(attachments[199]["filename"], "f199.bin");
}

#[test]
fn what_a_message_does_not_say_is_null_and_the_recorded_subject_stands_in() {
    let (_, data) = payload_of("X-Only: this\r\n\r\nbody\r\n", 1024 * 1024);
    assert_eq!(data["route_id"], Value::Null);
    assert_eq!(data["connection"]["helo"], Value::Null);
    assert_eq!(data["envelope"]["from"], "");
    assert_eq!(data["dmarc_flagged"], true);
    let content = &data["message"];
    assert_eq!(content["subject"], "recorded");
    for name in ["message_id", "from", "date", "in_reply_to", "reply_to", "html"] {
        assert_eq!(content[name], Value::Null, "{name}");
    }

    assert_eq!(content["to"], Value::Array(Vec::new()));
}

#[test]
fn references_and_reply_addresses_are_listed() {
    let raw = "Reply-To: Team <team@sender.test>, b@sender.test\r\nIn-Reply-To: <2@x.test>\r\n\
        References: <1@x.test>\r\n <2@x.test>\r\n\r\nbody\r\n";
    let (_, data) = payload_of(raw, 1024 * 1024);
    let content = &data["message"];
    assert_eq!(content["reply_to"], "Team <team@sender.test>, b@sender.test");
    assert_eq!(content["in_reply_to"], "<2@x.test>");
    assert_eq!(content["references"], serde_json::json!(["<1@x.test>", "<2@x.test>"]));
}
