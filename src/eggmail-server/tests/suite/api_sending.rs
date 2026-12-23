use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::ids;
use eggmail_mime::{HeaderId, MimeMessage};
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::api::send_budget::SendBudget;
use eggmail_smtp_server::MailGate;
use eggmail_storage::records::{DomainStatus, MessageSource, Suppression, SuppressionReason};
use http::Method;
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, ApiSetup, message_with, with_settings};
use crate::intake_rig::domain_of;
use crate::stores::{HOUR, only};

const MESSAGES: &str = "/api/v1/messages";
const RAW_MESSAGES: &str = "/api/v1/messages/raw";
const PRE_BUILT: &str = "From: noreply@example.com\r\nTo: dest@gmail.test\r\nSubject: Pre-built\r\n\
    X-Pre-Signed: yes\r\n\r\nhello raw\r\n";

pub(crate) fn attachment(name: &str, content_type: &str, content: &[u8]) -> Value {
    json!({ "filename": name, "content_type": content_type, "content": STANDARD.encode(content) })
}

fn raw_message(message: &str) -> Value {
    json!({ "from": "noreply@example.com", "to": ["dest@gmail.test"], "raw": STANDARD.encode(message) })
}

impl ApiRig {
    pub(crate) async fn raw_of(&self, answer: &Answer) -> Vec<u8> {
        let raw = self.queue.raw(answer.uuid()).await.expect("the queue is readable");
        raw.expect("the message is queued").to_vec()
    }

    async fn queued_recipients(&self) -> Vec<String> {
        let mut recipients: Vec<_> =
            self.claim_deliveries().await.iter().map(|delivery| delivery.recipient.to_string()).collect();
        recipients.sort();
        recipients
    }
}

#[test]
fn messages_beyond_the_budget_are_told_to_retry() {
    let budget = SendBudget::new(1000);
    let first = budget.reserve(600).expect("the budget is free");
    let refused = budget.reserve(600).err().expect("the budget is used");
    assert_eq!((refused.code, refused.retry_after), (ErrorCode::RateLimited, Some(std::time::Duration::from_secs(1))));
    assert_eq!(budget.reserved(), 600);
    let second = budget.reserve(400).expect("it fits exactly");
    assert_eq!(budget.reserved(), 1000);
    drop((first, second));
    assert_eq!(budget.reserved(), 0);
    let larger_than_the_budget = budget.reserve(5000).expect("one large message passes when nothing else does");
    assert_eq!(budget.reserved(), 5000);
    drop(larger_than_the_budget);
    assert_eq!(budget.reserved(), 0);
}

on_both_stores! {
    async fn a_message_is_composed_and_queued_for_every_recipient(store) {
        let rig = ApiRig::new(store).await;
        let members = json!({
            "to": ["alex@gmail.test", "Pat <pat@outlook.test>"],
            "cc": ["cc@gmail.test"],
            "bcc": ["hidden@gmail.test"],
            "reply_to": "support@example.com",
            "html": "<p>html body</p>",
            "headers": { "X-Campaign": "autumn" },
            "tags": ["welcome"],
        });
        let answer = rig.acme_key().await.send_message(members).await.is_accepted();
        assert_eq!((&answer["status"], &answer["recipients"]), (&json!("queued"), &json!(4)));
        assert_eq!(ids::compact(answer.uuid()), answer.id());
        assert_eq!(rig.server.delivery_wakes.count(), 1);

        let raw = rig.raw_of(&answer).await;
        let message = MimeMessage::parse(&raw);
        for (header, value) in [
            (HeaderId::Subject, "Hello"),
            (HeaderId::From, "Acme <noreply@example.com>"),
            (HeaderId::To, "alex@gmail.test, Pat <pat@outlook.test>"),
            (HeaderId::Cc, "cc@gmail.test"),
            (HeaderId::ReplyTo, "support@example.com"),
        ] {
            assert_eq!(message.headers().first_value(header).as_deref(), Some(value));
        }

        assert_eq!(message.headers().first_value_named("X-Campaign").as_deref(), Some("autumn"));
        assert_eq!(message.headers().count_of(HeaderId::Bcc), 0);
        assert!(message.headers().first_value(HeaderId::MessageId).is_some_and(|id| id.ends_with("@example.com>")));
        assert!(!String::from_utf8_lossy(&raw).contains("hidden@gmail.test"));
        let bodies: Vec<_> = message.parts().filter(|part| !part.is_multipart()).collect();
        let texts: Vec<_> =
            bodies.iter().map(|part| String::from_utf8_lossy(&part.decoded_body()).trim().to_owned()).collect();
        assert_eq!(texts, ["plain body", "<p>html body</p>"]);

        let mut deliveries = rig.claim_deliveries().await;
        deliveries.sort_by_key(|delivery| delivery.recipient.to_string());
        let recipients: Vec<_> = deliveries.iter().map(|delivery| delivery.recipient.to_string()).collect();
        assert_eq!(recipients, ["alex@gmail.test", "cc@gmail.test", "hidden@gmail.test", "pat@outlook.test"]);
        for delivery in &deliveries {
            assert_eq!(delivery.envelope_from.to_string(), "noreply@example.com");
            assert_eq!(delivery.source, MessageSource::Api);
            assert_eq!(delivery.sending_domain.as_deref(), Some("example.com"));
        }
    }

    async fn a_repeated_recipient_counts_once(store) {
        let rig = ApiRig::new(store).await;
        let repeated = json!({ "to": ["a@gmail.test", "a@GMAIL.test", "a@gmail.test"] });
        let answer = rig.acme_key().await.send_message(repeated).await.is_accepted();
        assert_eq!(answer["recipients"], 1);
        assert_eq!(rig.queued_recipients().await, ["a@gmail.test"]);
    }

    async fn attachments_keep_their_bytes_and_content_ids(store) {
        let rig = ApiRig::new(store).await;
        let contract: Vec<u8> = b"%PDF-1.4 fake".iter().copied().chain(0..200).collect();
        let mut logo = attachment("logo.png", "image/png", &[1, 2, 3, 4]);
        logo["content_id"] = json!("logo");
        let members = json!({
            "html": "<img src=\"cid:logo\">",
            "attachments": [attachment("contract.pdf", "application/pdf", &contract), logo],
        });
        let answer = rig.acme_key().await.send_message(members).await.is_accepted();
        let raw = rig.raw_of(&answer).await;
        let message = MimeMessage::parse(&raw);
        let named = |name: &str| {
            let part = message.parts().find(|part| part.file_name().as_deref() == Some(name));
            part.unwrap_or_else(|| panic!("{name} is attached"))
        };
        assert_eq!(named("contract.pdf").decoded_body(), contract);
        assert_eq!(named("contract.pdf").content_type().mime_type(), "application/pdf");
        assert_eq!(named("logo.png").content_id().as_deref(), Some("logo"));
    }

    async fn the_sending_domain_must_be_verified_for_the_tenant(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for (name, status, is_paused) in [
            ("pending.test", DomainStatus::Pending, false),
            ("failed.test", DomainStatus::Failed, false),
            ("paused.test", DomainStatus::Verified, true),
            ("flaky.test", DomainStatus::TemporaryFailure, false),
        ] {
            let mut domain = domain_of(&rig.acme, name, status);
            domain.sending_paused = is_paused;
            rig.save_domain(domain).await;
        }

        for (from, reason) in [
            ("someone@globex.test", "sender_domain_not_registered"),
            ("x@unknown.test", "sender_domain_not_registered"),
            ("x@pending.test", "sender_domain_not_verified"),
            ("x@failed.test", "sender_domain_verification_failed"),
            ("x@paused.test", "sending_paused"),
        ] {
            let refused = key.send_message(json!({ "from": from })).await.is_problem(ErrorCode::DomainNotVerified);
            assert_eq!(refused["reason"], reason, "{from}");
        }

        key.send_message(json!({ "from": "x@flaky.test" })).await.is_accepted();
        key.send_message(json!({ "from": "x@news.example.com" })).await.is_accepted();
    }

    async fn problems_name_every_field(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        key.post(MESSAGES, json!({})).await.is_invalid(&["from", "to", "subject", "text"]);
        let addresses = json!({ "to": ["ok@x.test", "not an address"], "cc": ["@nope"], "reply_to": "also bad" });
        key.send_message(addresses).await.is_invalid(&["to[1]", "cc[0]", "reply_to"]);
        let attachments = json!([
            { "filename": "", "content_type": "application/pdf", "content": "AAAA" },
            { "filename": "x.bin", "content_type": "multipart/mixed", "content": "AAAA" },
            { "filename": "y.bin", "content_type": "application/pdf" },
            { "filename": "z.bin", "content": "AAAA", "content_id": "<logo>" },
        ]);
        key.send_message(json!({ "attachments": attachments })).await.is_invalid(&[
            "attachments[0].filename",
            "attachments[1].content_type",
            "attachments[2].content",
            "attachments[3].content_id",
        ]);
        let not_base64 = json!({ "attachments": [{ "filename": "a.txt", "content": "***not base64***" }] });
        let refused = key.send_message(not_base64).await.is_invalid(&["attachments[0].content"]);
        assert_eq!(refused["errors"][0]["message"], "Not valid base64.");
        assert_eq!(rig.queued_recipients().await, [""; 0]);
    }

    async fn header_injection_is_refused(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        key.send_message(json!({ "subject": "Hi\r\nBcc: evil@x.test" })).await.is_invalid(&["subject"]);
        for (name, value) in [
            ("X-Ok", "a\r\nBcc: evil@x.test"),
            ("X-Bad\r\nName", "v"),
            ("X-Ok", "a\0b"),
            ("From", "x"),
            ("Bcc", "x"),
            ("DKIM-Signature", "x"),
            ("Received", "x"),
            ("X-Mta-Anything", "x"),
            ("Content-Type", "x"),
        ] {
            key.send_message(json!({ "headers": { name: value } })).await.is_invalid(&["headers"]);
        }

        assert_eq!(rig.queued_recipients().await, [""; 0]);
    }

    async fn the_number_of_recipients_is_limited(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let recipients = |count: usize| (0..count).map(|number| format!("u{number}@gmail.test")).collect::<Vec<_>>();
        key.send_message(json!({ "to": recipients(51) })).await.is_invalid(&["to"]);
        let answer = key.send_message(json!({ "to": recipients(50) })).await.is_accepted();
        assert_eq!(answer["recipients"], 50);
    }

    async fn a_message_over_the_size_limit_is_refused(store) {
        let rig = ApiRig::with(store, with_settings(&[("Smtp:MaxMessageSize", "10000")])).await;
        let key = rig.acme_key().await;
        let large = json!({ "attachments": [attachment("big.bin", "application/octet-stream", &[0; 20_000])] });
        key.send_message(large).await.is_problem(ErrorCode::PayloadTooLarge);
        let raw = raw_message(&format!("{PRE_BUILT}{}\r\n", "x".repeat(20_000)));
        key.post(RAW_MESSAGES, raw).await.is_problem(ErrorCode::PayloadTooLarge);
        assert_eq!(rig.queued_recipients().await, [""; 0]);
    }

    async fn a_send_request_has_its_own_size_limit(store) {
        let limits = with_settings(&[("Api:MaxSendBodyBytes", "5000"), ("Api:MaxBodyBytes", "1000")]);
        let rig = ApiRig::with(store, limits).await;
        let key = rig.acme_key().await;
        let of_size = |bytes: usize| {
            json!({ "attachments": [attachment("a.bin", "application/octet-stream", &vec![0; bytes])] })
        };
        key.send_message(of_size(20_000)).await.is_problem(ErrorCode::PayloadTooLarge);
        key.send_message(of_size(2000)).await.is_accepted();
    }

    async fn a_suppressed_recipient_counts_in_the_answer(store) {
        let rig = ApiRig::new(store).await;
        let suppression = Suppression {
            tenant_id: rig.acme.id,
            address: "blocked@gmail.test".to_owned(),
            reason: SuppressionReason::Manual,
            source: None,
            created_at: rig.now(),
            message_id: None,
        };
        rig.config.add_suppression(&suppression).await.expect("the suppression is saved");
        let to = json!({ "to": ["blocked@gmail.test", "fine@gmail.test"] });
        let answer = rig.acme_key().await.send_message(to).await.is_accepted();
        assert_eq!(answer["recipients"], 2);
        assert_eq!(rig.queued_recipients().await, ["blocked@gmail.test", "fine@gmail.test"]);
    }

    async fn international_recipients_are_accepted(store) {
        let rig = ApiRig::new(store).await;
        let members = json!({ "to": ["用户@例子.test"], "subject": "Grüße" });
        let answer = rig.acme_key().await.send_message(members).await.is_accepted();
        assert!(String::from_utf8_lossy(&rig.raw_of(&answer).await).contains("Subject: Grüße\r\n"));
        assert!(only(rig.claim_deliveries().await).recipient.is_international());
    }

    async fn a_pre_built_message_is_queued_as_it_is(store) {
        let rig = ApiRig::new(store).await;
        let answer = rig.acme_key().await.post(RAW_MESSAGES, raw_message(PRE_BUILT)).await.is_accepted();
        assert_eq!(answer["recipients"], 1);
        let queued = String::from_utf8(rig.raw_of(&answer).await).expect("the message is text");
        assert!(queued.contains("X-Pre-Signed: yes\r\n"), "{queued}");
        assert!(queued.ends_with("\r\n\r\nhello raw\r\n"), "{queued}");
    }

    async fn a_pre_built_message_is_checked_like_a_composed_one(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let spoofed = raw_message(&PRE_BUILT.replace("noreply@example.com", "ceo@globex.test"));
        key.post(RAW_MESSAGES, spoofed).await.is_problem(ErrorCode::DomainNotVerified);
        let not_base64 = json!({ "from": "a@example.com", "to": ["b@x.test"], "raw": "%%%" });
        key.post(RAW_MESSAGES, not_base64).await.is_invalid(&["raw"]);
        let without_sender = raw_message("Subject: no from\r\n\r\nbody\r\n");
        key.post(RAW_MESSAGES, without_sender).await.is_problem(ErrorCode::ValidationFailed);
        let empty = json!({ "from": "a@example.com", "to": [], "raw": "" });
        key.post(RAW_MESSAGES, empty).await.is_invalid(&["raw", "to"]);
    }

    async fn line_endings_become_crlf(store) {
        let rig = ApiRig::new(store).await;
        let message = raw_message(&PRE_BUILT.replace("\r\n", "\n"));
        let answer = rig.acme_key().await.post(RAW_MESSAGES, message).await.is_accepted();
        let queued = String::from_utf8(rig.raw_of(&answer).await).expect("the message is text");
        assert_eq!(queued.matches('\n').count(), queued.matches("\r\n").count(), "{queued:?}");
        assert!(queued.ends_with("\r\n\r\nhello raw\r\n"), "{queued:?}");
    }

    async fn the_same_key_and_body_queue_one_message(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await.with("Idempotency-Key", "order-1001");
        let first = key.send_message(json!({})).await.is_accepted();
        let again = key.send_message(json!({})).await.is_accepted();
        assert_eq!(first.json, again.json);
        assert_eq!(first.header("Idempotent-Replayed"), None);
        assert_eq!(again.header("Idempotent-Replayed"), Some("true"));
        assert_eq!(rig.queued_recipients().await, ["alex@gmail.test"]);
    }

    async fn the_same_key_with_another_request_is_a_conflict(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await.with("Idempotency-Key", "k1");
        key.send_message(json!({})).await.is_accepted();
        key.send_message(json!({ "subject": "Different" })).await.is_problem(ErrorCode::IdempotencyConflict);
        key.post(RAW_MESSAGES, raw_message(PRE_BUILT)).await.is_problem(ErrorCode::IdempotencyConflict);
        assert_eq!(rig.queued_recipients().await, ["alex@gmail.test"]);
    }

    async fn an_idempotency_key_belongs_to_a_tenant_and_expires(store) {
        let rig = ApiRig::new(store).await;
        let acme = rig.acme_key().await.with("Idempotency-Key", "shared");
        let globex = rig.key_of(&rig.globex).await.with("Idempotency-Key", "shared");
        let first = acme.sent(json!({})).await;
        assert_ne!(first, globex.sent(json!({ "from": "me@globex.test" })).await);
        rig.pass(25 * HOUR);
        assert_ne!(first, acme.sent(json!({ "subject": "Different" })).await);
    }

    async fn unusable_idempotency_keys_are_refused(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let too_long = "k".repeat(256);
        for name in [
            "has space",
            "tab\there",
            too_long.as_str(),
            "inbound:0198f0d2b4e87c3a9d1e2f3a4b5c6d7e",
            "INBOUND:anything",
            "eggmail-dsn:0123456789abcdef",
            "mailbox:0198f0d2b4e87c3a9d1e2f3a4b5c6d7e:anything",
        ] {
            let client = key.clone().with("Idempotency-Key", name);
            client.send_message(json!({})).await.is_invalid(&["Idempotency-Key"]);
        }

        assert_eq!(rig.queued_recipients().await, [""; 0]);
    }

    async fn a_refused_request_leaves_its_key_free(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await.with("Idempotency-Key", "retry-me");
        key.send_message(json!({ "from": "x@unknown.test" })).await.is_problem(ErrorCode::DomainNotVerified);
        key.send_message(json!({})).await.is_accepted();
    }

    async fn without_a_key_every_request_is_a_message(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        assert_ne!(key.sent(json!({})).await, key.sent(json!({})).await);
    }

    async fn sending_needs_the_scope_and_a_tenant(store) {
        let rig = ApiRig::new(store).await;
        let reader = rig.key_with(&rig.acme, &[Scope::Read]).await;
        reader.send_message(json!({})).await.is_problem(ErrorCode::Forbidden);
        rig.anonymous().send_message(json!({})).await.is_problem(ErrorCode::Unauthorized);
        rig.signed_in("root").await.send_message(json!({})).await.is_invalid(&["X-Tenant-Id"]);
        rig.admin_of(&rig.acme).await.send_message(json!({})).await.is_accepted();
        rig.suspend(&rig.acme).await;
        rig.acme_key().await.send_message(json!({})).await.is_problem(ErrorCode::TenantDisabled);
    }

    async fn a_large_message_is_read_without_blocking_the_server(store) {
        let rig = ApiRig::new(store).await;
        let content = vec![7; 2 * 1024 * 1024];
        let members = json!({ "attachments": [attachment("big.bin", "application/octet-stream", &content)] });
        let body = message_with(members).to_string();
        let answer = rig.acme_key().await.send_json(Method::POST, MESSAGES, &body).await.is_accepted();
        let raw = rig.raw_of(&answer).await;
        let message = MimeMessage::parse(&raw);
        let attached = message.parts().find(|part| part.is_attachment()).expect("the file is attached");
        assert_eq!(attached.decoded_body(), content);
    }

    async fn while_the_server_does_not_accept_mail_every_send_is_told_to_come_back(store) {
        let mail_gate = MailGate::default();
        let setup = ApiSetup { mail_gate: mail_gate.clone(), ..ApiSetup::default() };
        let rig = ApiRig::with(store, setup).await;
        let key = rig.acme_key().await;
        mail_gate.close();
        for (path, body) in [(MESSAGES, message_with(json!({}))), (RAW_MESSAGES, raw_message(PRE_BUILT))] {
            let refused = key.post(path, body).await.is_problem(ErrorCode::NotReady);
            assert!(refused.string("detail").contains("its storage is being switched"), "{refused:?}");
            assert!(refused.header("Retry-After").is_some(), "{refused:?}");
        }

        assert!(rig.queued_recipients().await.is_empty());
        key.get(MESSAGES).await.is_ok();
        mail_gate.open();
        key.sent(json!({})).await;
    }
}
