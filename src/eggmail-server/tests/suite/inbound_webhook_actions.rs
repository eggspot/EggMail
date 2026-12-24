use std::time::Duration;

use eggmail_core::ids;
use eggmail_storage::records::{InboundActionState, InboundMessage, InboundWebhookFormat};
use eggmail_testkit::ReceivedCall;
use eggmail_webhooks::{SigningSecret, sign};
use serde_json::{Value, json};

use crate::action_rig::{ActionRig, ActionSetup, SECRET, message_with_body, protected, simple_message};
use crate::inbound_rig::CLIENT;
use crate::stores::{MINUTE, START, TestStore, only};

const FIRST_RETRY: Duration = Duration::from_secs(10);
const PAST_EVERY_RETRY: Duration = Duration::from_mins(11);
const WITH_FILE: &str = "From: Alice <alice@sender.test>\r\nTo: Support <support@example.com>, other@example.com\r\n\
    Cc: cc@example.com\r\nSubject: With file\r\nMessage-ID: <m2@sender.test>\r\nMIME-Version: 1.0\r\n\
    Content-Type: multipart/mixed; boundary=\"b1\"\r\n\r\n\
    --b1\r\nContent-Type: text/plain; charset=utf-8\r\n\r\nSee attached.\r\n\
    --b1\r\nContent-Type: text/html; charset=utf-8\r\n\r\n<p>See <b>attached</b>.</p>\r\n\
    --b1\r\nContent-Type: application/pdf; name=\"report.pdf\"\r\n\
    Content-Disposition: attachment; filename=\"report.pdf\"\r\nContent-Transfer-Encoding: base64\r\n\r\n\
    SGVsbG8gd29ybGQ=\r\n--b1--\r\n";

fn event_in(call: &ReceivedCall) -> Value {
    serde_json::from_slice(&call.body).expect("valid JSON")
}

fn is_signed(call: &ReceivedCall, webhook_id: &str) {
    let seconds = call.header("webhook-timestamp").expect("a timestamp").parse().expect("a number");
    let secret = SigningSecret::parse(SECRET).expect("a usable secret");
    let signature = sign(webhook_id, seconds, &call.body, &[secret]);
    assert_eq!(call.header("webhook-id"), Some(webhook_id));
    assert_eq!(call.header("webhook-signature"), Some(signature.as_str()));
}

fn outcome_of(message: &InboundMessage) -> (InboundActionState, i64, Option<&str>) {
    (message.action_state, message.action_attempts, message.action_last_error.as_deref())
}

fn lose_the_endpoints_of_routes(store: &TestStore) {
    let file = store.options.sqlite.data_directory.join("config.db");
    let connection = rusqlite::Connection::open(file).expect("the database opens");
    connection.execute("UPDATE inbound_route SET webhook_endpoint_id = NULL", []).expect("the routes are changed");
}

async fn start_with_raw_format(store: TestStore, settings: &[(&'static str, &'static str)]) -> ActionRig {
    let setup = ActionSetup {
        settings: settings.to_vec(),
        webhook_format: InboundWebhookFormat::RawMime,
        ..ActionSetup::default()
    };
    ActionRig::start_with(store, setup).await
}

on_both_stores! {
    async fn the_json_format_is_signed_and_names_attachments_by_reference(store) {
        let rig = ActionRig::start(store).await;
        let message = rig.receive(WITH_FILE).await;
        assert_eq!(rig.run_due().await, 1);
        let call = only(rig.receiver.calls());
        let id = ids::compact(message.id);
        is_signed(&call, &format!("evt_{id}"));
        assert!(call.request_line.starts_with("POST /inbound "), "{}", call.request_line);
        assert_eq!(call.header("content-type"), Some("application/json; charset=utf-8"));

        let event = event_in(&call);
        assert_eq!(event["id"], format!("evt_{id}"));
        assert_eq!(event["type"], "inbound.message.received");
        let data = &event["data"];
        let expected = json!({
            "inbound_id": id,
            "domain": "example.com",
            "route_id": ids::compact(rig.route.id),
            "size": WITH_FILE.len(),
            "dmarc_flagged": false,
            "connection": { "remote_ip": CLIENT, "helo": "mail.sender.test", "tls": true },
            "envelope": { "from": "alice@sender.test", "to": "support@example.com" },
            "auth": {
                "spf": { "result": "pass", "domain": "sender.test" },
                "spf_helo": { "result": "pass" },
                "dkim": { "result": "pass", "domain": "sender.test" },
                "dmarc": { "result": "pass", "policy": "reject" },
                "arc": { "result": "none" },
            },
            "attachments": [{
                "index": 0,
                "filename": "report.pdf",
                "content_type": "application/pdf",
                "size": 11,
                "content_id": null,
                "disposition": "attachment",
                "url": format!("/api/v1/inbound/messages/{id}/attachments/0"),
            }],
            "raw_url": format!("/api/v1/inbound/messages/{id}/raw"),
        });
        for (name, value) in expected.as_object().expect("an object") {
            assert_eq!(&data[name], value, "{name}");
        }

        assert_eq!(data.get("retry_generation"), None);
        let content = &data["message"];
        assert_eq!(content["message_id"], "<m2@sender.test>");
        assert_eq!(content["subject"], "With file");
        assert_eq!(content["to"], json!(["Support <support@example.com>", "other@example.com"]));
        assert_eq!(content["cc"], json!(["cc@example.com"]));
        assert_eq!(content["reply_to"], Value::Null);
        assert_eq!(content["truncated"], false);
        assert!(content["text"].as_str().is_some_and(|text| text.contains("See attached.")));
        assert!(content["html"].as_str().is_some_and(|html| html.contains("<b>attached</b>")));
        assert!(!String::from_utf8_lossy(&call.body).contains("SGVsbG8"));

        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Done, 1, None));
        assert!(stored.has_raw);
    }

    async fn the_base_url_of_the_api_stands_before_every_path(store) {
        let settings = [("Inbound:ApiBaseUrl", "https://mail.example.com/")];
        let rig = ActionRig::start_with_settings(store, &settings).await;
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        let event = event_in(&only(rig.receiver.calls()));
        let id = ids::compact(message.id);
        assert_eq!(event["data"]["raw_url"], format!("https://mail.example.com/api/v1/inbound/messages/{id}/raw"));
    }

    async fn a_text_over_the_limit_is_cut_and_the_payload_says_so(store) {
        let rig = ActionRig::start_with_settings(store, &[("Inbound:Webhook:MaxTextBytes", "1024")]).await;
        rig.receive(message_with_body(&"x".repeat(5000))).await;
        rig.run_due().await;
        let event = event_in(&only(rig.receiver.calls()));
        let content = &event["data"]["message"];
        assert_eq!(content["truncated"], true);
        assert_eq!(content["text"].as_str().expect("a text").len(), 1024);
    }

    async fn a_hostile_message_cannot_break_the_payload(store) {
        let rig = ActionRig::start(store).await;
        let head = "From: \"Mallory\\\" <x@y.test>\r\nSubject: =?utf-16?B?2AA=?= \"quoted\" \u{1}\r\n\
            X-Evil: </script>\r\nContent-Type: text/plain\r\n\r\n";
        rig.receive([head.as_bytes(), b"\xff\xfe\r\n"].concat()).await;
        rig.run_due().await;
        let event = event_in(&only(rig.receiver.calls()));
        assert_eq!(event["type"], "inbound.message.received");
        let subject = event["data"]["message"]["subject"].as_str().expect("a subject");
        assert!(subject.contains("\"quoted\"") && !subject.contains('\u{1}'), "{subject:?}");
    }

    async fn the_raw_format_posts_the_stored_bytes_with_the_envelope_in_plain_headers(store) {
        let rig = start_with_raw_format(store, &[]).await;
        let raw = simple_message();
        let sender = "weird \"name\"\r\nX-Injected: 1<bü@sender.test";
        let message = rig.receive_as(raw.clone(), |draft| draft.envelope_from = sender.to_owned()).await;
        rig.run_due().await;
        let call = only(rig.receiver.calls());
        assert_eq!(call.body, raw.as_bytes());
        let id = ids::compact(message.id);
        is_signed(&call, &format!("evt_{id}"));
        let expected = [
            ("content-type", "message/rfc822"),
            ("eggmail-inbound-id", id.as_str()),
            ("eggmail-envelope-to", "support@example.com"),
            ("eggmail-remote-ip", CLIENT),
            ("eggmail-spf", "pass"),
            ("eggmail-dkim", "pass"),
            ("eggmail-dmarc", "pass"),
            ("eggmail-arc", "none"),
            ("eggmail-dmarc-flagged", "false"),
        ];
        for (name, value) in expected {
            assert_eq!(call.header(name), Some(value), "{name}");
        }

        let from = call.header("eggmail-envelope-from").expect("the envelope sender");
        assert!(from.bytes().all(|byte| byte.is_ascii_graphic()), "{from}");
        assert!(from.contains("%20%22name%22") && from.contains("%C3%BC"), "{from}");
        assert_eq!(call.header("x-injected"), None);
    }

    async fn a_message_too_large_for_the_raw_format_fails_at_once_and_the_tenant_is_told(store) {
        let rig = start_with_raw_format(store, &[("Inbound:Webhook:MaxRawMessageBytes", "1024")]).await;
        rig.listen_for_failures().await;
        let message = rig.receive(message_with_body(&"y".repeat(2000))).await;
        rig.run_due().await;
        assert_eq!(rig.receiver.call_count(), 0);
        let error = "too_large_for_raw_webhook";
        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Failed, 1, Some(error)));
        let notice = only(rig.store.webhook_calls().await);
        let event: Value = serde_json::from_str(&notice.payload_json).expect("valid JSON");
        assert_eq!(event["type"], "inbound.action.failed");
        let expected = json!({
            "inbound_id": ids::compact(message.id),
            "route_id": ids::compact(rig.route.id),
            "action": "webhook",
            "error": error,
            "attempts": 1,
        });
        assert_eq!(event["data"], expected);
    }

    async fn a_failing_receiver_is_called_along_the_ladder_with_one_id_and_ends_failed_once(store) {
        let rig = ActionRig::start(store).await;
        rig.listen_for_failures().await;
        rig.receiver.answers(&[500]);
        let message = rig.receive(simple_message()).await;
        let error = Some("webhook_http_500");
        for (attempt, wait) in (1..).zip([FIRST_RETRY, MINUTE, 10 * MINUTE]) {
            assert_eq!(rig.run_due().await, 1);
            let stored = rig.message(message.id).await;
            assert_eq!(outcome_of(&stored), (InboundActionState::Pending, attempt, error));
            assert_eq!(stored.action_next_attempt_at, Some(rig.store.now() + wait));
            assert_eq!(rig.run_due().await, 0, "not due yet");
            rig.store.pass(wait);
        }

        assert_eq!(rig.run_due().await, 1);
        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Failed, 4, error));
        assert_eq!(rig.receiver.webhook_ids(), vec![format!("evt_{}", ids::compact(message.id)); 4]);
        only(rig.store.webhook_calls().await);
    }

    async fn a_manual_retry_is_a_new_event_for_the_receiver(store) {
        let rig = ActionRig::start(store).await;
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        rig.retry(&message).await;
        rig.run_due().await;
        let id = format!("evt_{}", ids::compact(message.id));
        assert_eq!(rig.receiver.webhook_ids(), [id.clone(), format!("{id}-1")]);
        assert_eq!(rig.message(message.id).await.retry_generation, 1);
        assert_eq!(event_in(&rig.receiver.calls()[1])["data"]["retry_generation"], 1);
    }

    async fn a_disabled_endpoint_keeps_the_mail_waiting_until_the_ladder_ends(store) {
        let rig = ActionRig::start(store).await;
        let disabled = rig.store.config.disable_webhook_endpoint(rig.endpoint.id, "off", START).await;
        assert!(disabled.expect("the endpoint can be disabled"));
        let delivered = rig.receive(simple_message()).await;
        rig.run_due().await;
        let error = Some("endpoint_disabled");
        assert_eq!(outcome_of(&rig.message(delivered.id).await), (InboundActionState::Pending, 1, error));
        rig.change_endpoint(|_| {}).await;
        rig.store.pass(FIRST_RETRY);
        rig.run_due().await;
        assert_eq!(rig.message(delivered.id).await.action_state, InboundActionState::Done);
        assert_eq!(rig.receiver.call_count(), 1);

        rig.change_endpoint(|endpoint| endpoint.enabled = false).await;
        let given_up = rig.receive(simple_message()).await;
        for _ in 0..4 {
            rig.run_due().await;
            rig.store.pass(PAST_EVERY_RETRY);
        }

        assert_eq!(outcome_of(&rig.message(given_up.id).await), (InboundActionState::Failed, 4, error));
        assert_eq!(rig.receiver.call_count(), 1);
        rig.change_endpoint(|_| {}).await;
        rig.retry(&given_up).await;
        rig.run_due().await;
        assert_eq!(rig.message(given_up.id).await.action_state, InboundActionState::Done);
    }

    async fn a_410_switches_the_endpoint_off_and_the_message_stays_on_its_ladder(store) {
        let rig = ActionRig::start(store).await;
        rig.receiver.answers(&[410]);
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        let endpoint = rig.stored_endpoint().await;
        assert!(!endpoint.enabled);
        assert!(endpoint.disabled_reason.is_some_and(|reason| reason.contains("410")));
        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Pending, 1, Some("webhook_gone")));
    }

    async fn failures_start_the_streak_of_an_endpoint_and_a_success_ends_it(store) {
        let rig = ActionRig::start(store).await;
        rig.receiver.answers(&[503, 200]);
        rig.receive(simple_message()).await;
        rig.run_due().await;
        assert!(rig.stored_endpoint().await.failing_since.is_some());
        rig.store.pass(FIRST_RETRY);
        rig.run_due().await;
        assert_eq!(rig.stored_endpoint().await.failing_since, None);
    }

    async fn a_receiver_that_asks_for_a_pause_gets_a_minute_more(store) {
        let rig = ActionRig::start(store).await;
        rig.receiver.answers(&[429]);
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        let due = rig.message(message.id).await.action_next_attempt_at;
        assert_eq!(due, Some(rig.store.now() + FIRST_RETRY + MINUTE));
    }

    async fn an_endpoint_of_another_tenant_never_receives_the_mail(store) {
        let rig = ActionRig::start(store).await;
        let other = rig.store.add_tenant("Globex", START, true).await;
        rig.change_endpoint(|endpoint| endpoint.tenant_id = other.id).await;
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        assert_eq!(rig.receiver.call_count(), 0);
        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Failed, 1, Some("endpoint_not_of_tenant")));
    }

    async fn nothing_is_ever_sent_unsigned(store) {
        let rig = ActionRig::start(store).await;
        let error = Some("secret_unreadable");
        let waiting = rig.receive(simple_message()).await;
        rig.secrets.set_down(true);
        rig.run_due().await;
        assert_eq!(outcome_of(&rig.message(waiting.id).await), (InboundActionState::Pending, 1, error));
        assert_eq!(rig.receiver.call_count(), 0);
        rig.secrets.set_down(false);
        rig.store.pass(FIRST_RETRY);
        rig.run_due().await;
        assert_eq!(rig.message(waiting.id).await.action_state, InboundActionState::Done);

        for unusable in ["", "   ", "whsec_not base64!"] {
            rig.change_endpoint(|endpoint| endpoint.secret_protected = protected(unusable)).await;
            let message = rig.receive(simple_message()).await;
            rig.run_due().await;
            let stored = rig.message(message.id).await;
            assert_eq!(outcome_of(&stored), (InboundActionState::Failed, 1, error), "{unusable:?}");
        }

        assert_eq!(rig.receiver.call_count(), 1);
    }
}

on_sqlite_store! {
    async fn an_internal_address_is_not_called_and_the_error_is_a_code(store) {
        let rig = ActionRig::start_with(store, ActionSetup { blocks_loopback: true, ..ActionSetup::default() }).await;
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Pending, 1, Some("webhook_ssrf_blocked")));
        assert_eq!(rig.receiver.http.connections(), 0);
    }

    async fn an_allowed_address_where_nothing_listens_is_a_failed_connection(store) {
        let rig = ActionRig::start(store).await;
        let unused = tokio::net::TcpListener::bind("127.0.0.1:0").await.expect("a free port");
        let port = unused.local_addr().expect("a bound address").port();
        drop(unused);
        rig.change_endpoint(|endpoint| endpoint.url = format!("http://hooks.example.test:{port}/x")).await;
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Pending, 1, Some("webhook_connect_failed")));
    }

    async fn a_note_that_cannot_be_kept_does_not_hide_what_the_receiver_said(store) {
        let rig = ActionRig::start(store).await;
        rig.store.add_webhook_for(&rig.tenant, &["webhook.endpoint.disabled"]).await;
        rig.receiver.answers(&[410]);
        let message = rig.receive(simple_message()).await;
        let queue = rig.store.options.sqlite.data_directory.join("queue.db");
        let refuse_events = "CREATE TRIGGER refuse_events BEFORE INSERT ON webhook_outbox \
            BEGIN SELECT RAISE(ABORT, 'the disk is full'); END";
        let connection = rusqlite::Connection::open(queue).expect("the database opens");
        connection.execute_batch(refuse_events).expect("the change is applied");
        rig.run_due().await;
        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Pending, 1, Some("webhook_gone")));
        assert!(!rig.stored_endpoint().await.enabled);
        assert!(rig.store.logged().iter().any(|line| line.contains("could not be noted")));
    }

    async fn a_route_that_lost_its_endpoint_waits_for_one(store) {
        let rig = ActionRig::start(store).await;
        lose_the_endpoints_of_routes(&rig.store);
        let message = rig.receive(simple_message()).await;
        rig.run_due().await;
        let stored = rig.message(message.id).await;
        assert_eq!(outcome_of(&stored), (InboundActionState::Pending, 1, Some("endpoint_missing")));
    }
}
