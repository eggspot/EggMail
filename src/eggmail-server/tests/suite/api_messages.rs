use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::{ids, timestamps};
use eggmail_mime::{HeaderId, MimeMessage};
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{
    DeliveryAttempt, DeliveryOutcome, Domain, DomainStatus, MessageQuery, TlsInfo, WebhookOutboxItem,
};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_rig::{Answer, ApiRig, Client, items_of, texts_of};
use crate::intake_rig::domain_of;
use crate::stores::{DAY, HOUR, MINUTE, START, TestStore, only};

const MESSAGES: &str = "/api/v1/messages";

fn id_of(text: &str) -> Uuid {
    text.parse().expect("an id")
}

fn ids_in(answer: &Answer) -> Vec<&str> {
    texts_of(answer.items(), "id")
}

fn with_file(subject: &str) -> Value {
    json!({ "subject": subject, "attachments": [{ "filename": "a.bin", "content": STANDARD.encode([9, 8, 7]) }] })
}

async fn without_history(store: TestStore) -> ApiRig {
    ApiRig::new(store.reopen_with(|options| options.history.mode = HistoryMode::StatsOnly).await).await
}

impl ApiRig {
    pub(crate) async fn deliver_over_tls(&self) {
        for delivery in self.claim_deliveries().await {
            let tls = TlsInfo {
                used: true,
                version: Some("TLS 1.3".to_owned()),
                cipher_suite: Some("TLS_AES_256_GCM_SHA384".to_owned()),
                verified: true,
                policy_applied: Some("mta-sts".to_owned()),
                ..TlsInfo::default()
            };
            let attempt = DeliveryAttempt {
                smtp_code: Some(250),
                enhanced_code: Some("2.0.0".to_owned()),
                message: Some("250 OK".to_owned()),
                mx_host: Some("mx.gmail.test".to_owned()),
                route: Some("direct".to_owned()),
                tls: Some(tls),
                ..DeliveryAttempt::new(delivery.delivery_id, DeliveryOutcome::Delivered, self.now())
            };
            self.queue.record_attempt(attempt).await.expect("the attempt is recorded");
        }
    }

    async fn deliver_all(&self) {
        self.deliver_everything(self.now()).await;
    }

    async fn waiting(&self) -> i64 {
        self.queue.statistics().await.expect("the queue is readable").queued
    }

    async fn raw_text(&self, id: &str) -> String {
        self.queued_message(id_of(id)).await
    }
}

impl Client {
    async fn message(&self, id: &str) -> Answer {
        self.get(&format!("{MESSAGES}/{id}")).await
    }

    async fn resend(&self, id: &str) -> Answer {
        self.post_nothing(&format!("{MESSAGES}/{id}/resend")).await
    }

    async fn cancel(&self, id: &str) -> Answer {
        self.post_nothing(&format!("{MESSAGES}/{id}/cancel")).await
    }

    async fn cancel_for(&self, id: &str, recipients: Value) -> Answer {
        self.post(&format!("{MESSAGES}/{id}/cancel"), json!({ "recipients": recipients })).await
    }
}

on_both_stores! {
    async fn the_list_is_newest_first(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let first = key.sent(json!({ "subject": "First", "to": ["one@gmail.test"] })).await;
        rig.pass(MINUTE);
        let second = key.sent(json!({ "subject": "Second", "to": ["two@gmail.test", "three@gmail.test"] })).await;
        let list = key.get(MESSAGES).await.is_ok();
        assert_eq!(ids_in(&list), [&second, &first]);
        assert_eq!(list["next_cursor"], Value::Null);
        let newest = &list.items()[0];
        assert!(newest["size"].as_i64().is_some_and(|size| size > 100), "{newest}");
        let expected = json!({
            "id": second,
            "receivedAt": "2026-10-12T12:31:00.000Z",
            "subject": "Second",
            "from": "noreply@example.com",
            "recipients": ["three@gmail.test", "two@gmail.test"],
            "recipientCount": 2,
            "status": "queued",
            "size": newest["size"],
            "tags": [],
        });
        assert_eq!(newest, &expected);
    }

    async fn the_list_can_be_searched_and_paged(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for (subject, to) in
            [("Invoice 1", "alex@gmail.test"), ("Invoice 2", "pat@outlook.test"), ("Welcome", "alex@gmail.test")]
        {
            key.sent(json!({ "subject": subject, "to": [to] })).await;
            rig.pass(HOUR);
        }

        let (after_first, before_last) = (START + 30 * MINUTE, START + 90 * MINUTE);
        for (search, count) in [
            ("recipient=alex@gmail.test".to_owned(), 2),
            ("subject=invoice".to_owned(), 2),
            ("sender=NOREPLY@example.com".to_owned(), 3),
            ("sender=other@example.com".to_owned(), 0),
            ("status=queued".to_owned(), 3),
            ("status=delivered".to_owned(), 0),
            (format!("from={}", timestamps::iso_milliseconds(after_first)), 2),
            (format!("to={}", timestamps::iso_milliseconds(before_last)), 2),
        ] {
            let found = key.get(&format!("{MESSAGES}?{search}")).await.is_ok();
            assert_eq!(found.items().len(), count, "{search}");
        }

        let first_page = key.get(&format!("{MESSAGES}?limit=2")).await.is_ok();
        assert_eq!(texts_of(first_page.items(), "subject"), ["Welcome", "Invoice 2"]);
        let cursor = first_page.string("next_cursor");
        let last_page = key.get(&format!("{MESSAGES}?limit=2&cursor={cursor}")).await.is_ok();
        assert_eq!(texts_of(last_page.items(), "subject"), ["Invoice 1"]);
        assert_eq!(last_page["next_cursor"], Value::Null);
    }

    async fn unusable_search_values_are_refused(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let search = "limit=0&from=yesterday&to=nope";
        key.get(&format!("{MESSAGES}?{search}")).await.is_invalid(&["from", "to", "limit"]);
        for (search, field) in [
            ("cursor=garbage".to_owned(), "cursor"),
            ("cursor=%25%25".to_owned(), "cursor"),
            ("limit=1000".to_owned(), "limit"),
            ("limit=%2B5".to_owned(), "limit"),
            (format!("tag={}", "x".repeat(65)), "tag"),
            ("subject=a%00b".to_owned(), "subject"),
        ] {
            key.get(&format!("{MESSAGES}?{search}")).await.is_invalid(&[field]);
        }
    }

    async fn a_message_shows_its_content_and_events(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "subject": "Receipt", "text": "a receipt", "html": "<p>a receipt</p>" })).await;
        rig.deliver_over_tls().await;
        let detail = key.message(&id).await.is_ok();
        assert_eq!(detail.id(), id);
        assert_eq!(detail["tenantId"], ids::compact(rig.acme.id));
        assert_eq!((&detail["subject"], &detail["status"]), (&json!("Receipt"), &json!("delivered")));
        assert_eq!(detail["recipients"], json!(["alex@gmail.test"]));
        assert_eq!(detail["rawRetained"], false);
        let content = json!({
            "state": "available",
            "text": "a receipt",
            "html": "<p>a receipt</p>",
            "attachments": [],
            "truncated": false,
        });
        let shown = key.get(&format!("{MESSAGES}/{id}/content")).await.is_ok();
        for shown in [&detail["content"], &shown.json] {
            let mut trimmed = shown.clone();
            for body in ["text", "html"] {
                trimmed[body] = json!(shown[body].as_str().expect("a body").trim());
            }

            assert_eq!(trimmed, content);
        }

        let events = key.get(&format!("{MESSAGES}/{id}/events")).await.is_ok();
        let events = items_of(&events.json);
        assert_eq!(texts_of(events, "type"), ["queued", "delivered"]);
        assert_eq!(events[0]["tls"], Value::Null);
        let delivered = &events[1];
        assert_eq!(delivered["id"].as_str().map(str::len), Some(32));
        for (member, value) in [
            ("recipient", json!("alex@gmail.test")),
            ("smtpCode", json!(250)),
            ("enhancedCode", json!("2.0.0")),
            ("mxHost", json!("mx.gmail.test")),
            ("route", json!("direct")),
        ] {
            assert_eq!(delivered[member], value, "{member}");
        }

        let tls = json!({
            "used": true,
            "version": "TLS 1.3",
            "cipher": "TLS_AES_256_GCM_SHA384",
            "verified": true,
            "policy": "mta-sts",
            "startTlsAdvertised": false,
            "plaintextFallback": false,
        });
        assert_eq!(delivered["tls"], tls);
    }

    async fn attachments_are_listed_without_their_bytes(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let content = STANDARD.encode([0; 5000]);
        let file = json!({ "filename": "c.pdf", "content_type": "application/pdf", "content": content });
        let id = key.sent(json!({ "attachments": [file] })).await;
        let detail = key.message(&id).await.is_ok();
        let expected =
            json!([{ "filename": "c.pdf", "content_type": "application/pdf", "size": 5000, "content_id": null }]);
        assert_eq!(detail["content"]["attachments"], expected);
    }

    async fn expired_content_leaves_the_timeline(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({})).await;
        rig.deliver_all().await;
        rig.pass(8 * DAY);
        let detail = key.message(&id).await.is_ok();
        assert_eq!(detail["content"], json!({ "state": "body_expired", "attachments": [], "truncated": false }));
        let content = key.get(&format!("{MESSAGES}/{id}/content")).await.is_problem(ErrorCode::BodyExpired);
        assert_eq!(content["retention_days"], 7);
        assert_eq!(content["expired_at"], "2026-10-19T12:30:00.000Z");
        key.resend(&id).await.is_problem(ErrorCode::BodyExpired);
        let events = key.get(&format!("{MESSAGES}/{id}/events")).await.is_ok();
        assert_eq!(items_of(&events.json).len(), 2);
    }

    async fn an_unknown_id_is_not_found(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let unknown = ids::new_id().to_string();
        for id in [
            "ffffffffffffffffffffffffffffffff",
            "f82354e1c8e34b2e82dad07d476795df",
            "00000000000000000000000000000000",
            "not-an-id",
            unknown.as_str(),
        ] {
            key.message(id).await.is_problem(ErrorCode::MessageNotFound);
            key.get(&format!("{MESSAGES}/{id}/events")).await.is_problem(ErrorCode::MessageNotFound);
            key.get(&format!("{MESSAGES}/{id}/content")).await.is_problem(ErrorCode::MessageNotFound);
            key.resend(id).await.is_problem(ErrorCode::MessageNotFound);
            key.cancel(id).await.is_problem(ErrorCode::MessageNotFound);
        }
    }

    async fn a_message_past_the_history_is_gone(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({})).await;
        rig.pass(31 * DAY);
        key.message(&id).await.is_problem(ErrorCode::MessageNotFound);
    }

    async fn without_history_no_message_can_be_read(store) {
        let rig = without_history(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "tags": ["welcome"] })).await;
        let unknown = ids::compact(ids::new_id());
        for answer in [
            key.get(MESSAGES).await,
            key.get(&format!("{MESSAGES}?tag=welcome")).await,
            key.message(&id).await,
            key.message(&unknown).await,
            key.get(&format!("{MESSAGES}/{id}/events")).await,
            key.get(&format!("{MESSAGES}/{id}/content")).await,
            key.resend(&id).await,
        ] {
            assert_eq!(answer.is_problem(ErrorCode::HistoryNotRecorded)["history_mode"], "StatsOnly");
        }

        key.get("/api/v1/stats").await.is_ok();
        key.get("/api/v1/stats/recent-events").await.is_ok();
        let tagged = MessageQuery { tag: Some("welcome".to_owned()), ..MessageQuery::default() };
        assert!(rig.history.search(&tagged).await.expect("the history is readable").items.is_empty());
    }

    async fn a_tenant_sees_only_its_own_messages(store) {
        let rig = ApiRig::new(store).await;
        let (acme, globex) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        let secret = json!({ "from": "me@globex.test", "to": ["x@y.test"], "subject": "Secret of Globex" });
        let theirs = globex.sent(secret).await;
        let mine = acme.sent(json!({})).await;
        let list = acme.get(MESSAGES).await.is_ok();
        assert_eq!(ids_in(&list), [&mine]);
        acme.message(&theirs).await.is_problem(ErrorCode::MessageNotFound);
        acme.get(&format!("{MESSAGES}/{theirs}/events")).await.is_problem(ErrorCode::MessageNotFound);
        acme.get(&format!("{MESSAGES}/{theirs}/content")).await.is_problem(ErrorCode::MessageNotFound);
        acme.resend(&theirs).await.is_problem(ErrorCode::MessageNotFound);
        let search = format!("{MESSAGES}?recipient=x@y.test");
        assert!(acme.get(&search).await.is_ok().items().is_empty());
        assert_eq!(ids_in(&globex.get(&search).await.is_ok()), [&theirs]);
    }

    async fn a_message_without_files_is_composed_again(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let members = json!({ "subject": "Reset your password", "to": ["kim@icloud.test"], "html": "<p>reset</p>" });
        let id = key.sent(members).await;
        rig.deliver_all().await;
        let resent = key.resend(&id).await.is_accepted();
        assert_eq!(resent["recomposed"], true);
        assert_ne!(resent.id(), id);
        assert_eq!(rig.server.delivery_wakes.count(), 2);
        let raw = rig.raw_text(&resent.id()).await;
        let message = MimeMessage::parse(raw.as_bytes());
        let header = |id| message.headers().first_value(id).unwrap_or_default();
        assert_eq!(header(HeaderId::Subject), "Reset your password");
        assert_eq!(header(HeaderId::To), "kim@icloud.test");
        assert_eq!(header(HeaderId::From), "noreply@example.com");
        let bodies = message.parts().filter(|part| !part.is_multipart());
        let bodies = bodies.map(|part| String::from_utf8_lossy(&part.decoded_body()).trim().to_owned());
        let bodies: Vec<_> = bodies.collect();
        assert_eq!(bodies, ["plain body", "<p>reset</p>"]);
        let detail = key.message(&resent.id()).await.is_ok();
        assert_eq!((&detail["status"], &detail["recipients"]), (&json!("queued"), &json!(["kim@icloud.test"])));
    }

    async fn composing_again_reveals_no_hidden_recipient(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "to": ["a@gmail.test", "b@gmail.test"], "bcc": ["hidden@gmail.test"] })).await;
        let resent = key.resend(&id).await.is_accepted().id();
        let raw = rig.raw_text(&resent).await;
        assert!(!raw.contains("@gmail.test"), "{raw}");
        let mut detail = key.message(&resent).await.is_ok();
        let recipients = detail.json["recipients"].as_array_mut().expect("a list");
        recipients.sort_by_key(ToString::to_string);
        assert_eq!(recipients, &[json!("a@gmail.test"), json!("b@gmail.test"), json!("hidden@gmail.test")]);
    }

    async fn only_a_kept_message_with_files_can_be_sent_again(store) {
        let store = store.reopen_with(|options| options.content.allow_attachment_storage = true).await;
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let forgotten = key.sent(with_file("Not kept")).await;
        let mut members = with_file("Signed notice");
        members["store_attachments"] = json!(true);
        let kept = key.sent(members).await;
        let original = rig.raw_text(&kept).await;
        rig.deliver_all().await;
        key.resend(&forgotten).await.is_problem(ErrorCode::AttachmentsNotStored);
        assert_eq!(key.message(&kept).await.is_ok()["rawRetained"], true);
        let resent = key.resend(&kept).await.is_accepted();
        assert_eq!(resent["recomposed"], false);
        let again = rig.raw_text(&resent.id()).await;
        let without_trace = |message: &str| {
            let body = message.find("From:").expect("the message has a sender");
            message[body..].to_owned()
        };
        assert_eq!(without_trace(&again), without_trace(&original));
    }

    async fn shortened_content_is_not_composed_again(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "text": "x".repeat(300_000) })).await;
        assert_eq!(key.get(&format!("{MESSAGES}/{id}/content")).await.is_ok()["truncated"], true);
        key.resend(&id).await.is_problem(ErrorCode::Conflict);
    }

    async fn reading_and_resending_have_their_own_scopes(store) {
        let rig = ApiRig::new(store).await;
        let id = rig.acme_key().await.sent(json!({})).await;
        let reader = rig.key_with(&rig.acme, &[Scope::Read]).await;
        reader.resend(&id).await.is_problem(ErrorCode::Forbidden);
        reader.cancel(&id).await.is_problem(ErrorCode::Forbidden);
        let sender = rig.key_with(&rig.acme, &[Scope::Send]).await;
        sender.get(MESSAGES).await.is_problem(ErrorCode::Forbidden);
        sender.resend(&id).await.is_accepted();
        sender.cancel(&id).await.is_ok();
    }

    async fn resending_checks_the_sender_again(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({})).await;
        let domain = rig.config.find_domain("example.com").await.expect("the domains are readable");
        let paused = Domain { sending_paused: true, ..domain.expect("the domain exists") };
        rig.save_domain(paused).await;
        key.resend(&id).await.is_problem(ErrorCode::DomainNotVerified);
    }

    async fn tags_are_kept_shown_and_searched(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let welcome = key.sent(json!({ "tags": ["welcome", "autumn", "welcome"] })).await;
        rig.pass(MINUTE);
        let plain = key.sent(json!({})).await;
        rig.pass(MINUTE);
        let other = key.sent(json!({ "tags": ["welcome-back"] })).await;
        assert_eq!(key.message(&welcome).await.is_ok()["tags"], json!(["welcome", "autumn"]));
        assert_eq!(key.message(&plain).await.is_ok()["tags"], json!([]));
        let list = key.get(MESSAGES).await.is_ok();
        let tags: Vec<_> = list.items().iter().map(|item| item["tags"].clone()).collect();
        assert_eq!(tags, [json!(["welcome-back"]), json!([]), json!(["welcome", "autumn"])]);
        for (tag, expected) in [("welcome", vec![&welcome]), ("welcome-back", vec![&other]), ("nothing", vec![])] {
            let found = key.get(&format!("{MESSAGES}?tag={tag}")).await.is_ok();
            assert_eq!(ids_in(&found), expected, "{tag}");
        }
    }

    async fn cancelling_stops_every_waiting_recipient(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "to": ["b@gmail.test", "a@gmail.test"] })).await;
        let expected = json!({
            "id": id,
            "status": "cancelled",
            "cancelled": ["a@gmail.test", "b@gmail.test"],
            "inFlight": [],
            "transferHeld": [],
            "notWaiting": [],
        });
        assert_eq!(key.cancel(&id).await.is_ok().json, expected);
        assert!(rig.claim_deliveries().await.is_empty());
        let events = key.get(&format!("{MESSAGES}/{id}/events")).await.is_ok();
        let types = texts_of(items_of(&events.json), "type");
        assert_eq!(types.iter().filter(|name| **name == "cancelled").count(), 2, "{types:?}");
        assert_eq!(ids_in(&key.get(&format!("{MESSAGES}?status=cancelled")).await.is_ok()), [&id]);
    }

    async fn an_empty_object_cancels_like_no_body(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({})).await;
        let answer = key.post(&format!("{MESSAGES}/{id}/cancel"), json!({})).await.is_ok();
        assert_eq!(answer["cancelled"], json!(["alex@gmail.test"]));
    }

    async fn only_the_named_recipients_are_cancelled(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "to": ["a@gmail.test", "b@gmail.test"] })).await;
        let answer = key.cancel_for(&id, json!(["B@Gmail.test", "stranger@gmail.test"])).await.is_ok();
        assert_eq!(answer["cancelled"], json!(["b@gmail.test"]));
        assert_eq!(answer["notWaiting"], json!(["stranger@gmail.test"]));
        assert_eq!(answer["status"], "queued");
        assert_eq!(only(rig.claim_deliveries().await).recipient.to_string(), "a@gmail.test");
    }

    async fn a_recipient_being_delivered_is_left_alone(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "to": ["a@gmail.test", "b@gmail.test"] })).await;
        let held = only(rig.queue.claim("test", 1, rig.now(), 5 * MINUTE).await.expect("the queue is readable"));
        let in_flight = json!([held.recipient.to_string()]);
        let answer = key.cancel(&id).await.is_ok();
        assert_eq!(answer["inFlight"], in_flight);
        assert_eq!(items_of(&answer["cancelled"]).len(), 1);
        assert_eq!(key.cancel(&id).await.is_problem(ErrorCode::Conflict)["inFlight"], in_flight);
        let attempt = DeliveryAttempt::new(held.delivery_id, DeliveryOutcome::Delivered, rig.now());
        rig.queue.record_attempt(attempt).await.expect("the attempt is recorded");
        assert_eq!(key.message(&id).await.is_ok()["status"], "partial");
    }

    async fn a_finished_message_cannot_be_cancelled(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({})).await;
        rig.deliver_all().await;
        let answer = key.cancel_for(&id, json!(["alex@gmail.test"])).await.is_problem(ErrorCode::Conflict);
        assert_eq!(answer["notWaiting"], json!(["alex@gmail.test"]));
        key.cancel(&id).await.is_problem(ErrorCode::Conflict);
        assert_eq!(key.message(&id).await.is_ok()["status"], "delivered");
    }

    async fn an_unusable_list_of_recipients_cancels_nothing(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({})).await;
        let too_long = format!("{}@x.test", "a".repeat(400));
        let too_many: Vec<_> = (0..201).map(|number| format!("u{number}@x.test")).collect();
        for (recipients, field) in [
            (json!([]), "recipients"),
            (json!(["alex@gmail.test", "not an address"]), "recipients[1]"),
            (json!([too_long]), "recipients[0]"),
            (json!(too_many), "recipients"),
            (json!("alex@gmail.test"), "recipients"),
        ] {
            key.cancel_for(&id, recipients).await.is_invalid(&[field]);
        }

        key.post(&format!("{MESSAGES}/{id}/cancel"), json!({ "all": true })).await.is_invalid(&["all"]);
        assert_eq!(rig.waiting().await, 1);
    }

    async fn a_message_of_another_tenant_cannot_be_cancelled(store) {
        let rig = ApiRig::new(store).await;
        let (acme, globex) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        let theirs = globex.sent(json!({ "from": "me@globex.test", "to": ["x@y.test"] })).await;
        acme.cancel(&theirs).await.is_problem(ErrorCode::MessageNotFound);
        acme.cancel_for(&theirs, json!(["x@y.test"])).await.is_problem(ErrorCode::MessageNotFound);
        assert_eq!(rig.waiting().await, 1);
        rig.admin_of(&rig.globex).await.cancel(&theirs).await.is_ok();
    }

    async fn cancelling_from_a_session_needs_its_token(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let id = alice.sent(json!({})).await;
        rig.anonymous().cancel(&id).await.is_problem(ErrorCode::Unauthorized);
        alice.clone().without_csrf_token().cancel(&id).await.is_problem(ErrorCode::Forbidden);
        assert_eq!(rig.waiting().await, 1);
        alice.cancel(&id).await.is_ok();
    }

    async fn cancelling_works_without_history(store) {
        let rig = without_history(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "to": ["a@gmail.test", "b@gmail.test"] })).await;
        let answer = key.cancel_for(&id, json!(["a@gmail.test"])).await.is_ok();
        assert_eq!(answer["cancelled"], json!(["a@gmail.test"]));
        assert!(answer.json.get("status").is_none(), "{answer:?}");
        assert_eq!(only(rig.claim_deliveries().await).recipient.to_string(), "b@gmail.test");

        let gone = key.sent(json!({})).await;
        key.cancel(&gone).await.is_ok();
        key.cancel(&gone).await.is_problem(ErrorCode::MessageNotFound);
        key.cancel(&ids::compact(ids::new_id())).await.is_problem(ErrorCode::MessageNotFound);
    }

    async fn a_repeated_cancel_succeeds_and_changes_nothing(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "to": ["a@gmail.test", "b@gmail.test"] })).await;
        key.cancel_for(&id, json!(["a@gmail.test"])).await.is_ok();
        let again = key.cancel_for(&id, json!(["A@Gmail.test"])).await.is_ok();
        assert_eq!((&again["cancelled"], &again["status"]), (&json!([]), &json!("queued")));
        for recipients in [json!(["stranger@gmail.test"]), json!(["a@gmail.test", "stranger@gmail.test"])] {
            key.cancel_for(&id, recipients).await.is_problem(ErrorCode::Conflict);
        }

        key.cancel(&id).await.is_ok();
        let whole = key.cancel(&id).await.is_ok();
        assert_eq!((&whole["cancelled"], &whole["status"]), (&json!([]), &json!("cancelled")));
    }

    async fn a_cancel_tells_the_webhooks_of_the_tenant(store) {
        let rig = ApiRig::new(store).await;
        let watching = rig.add_webhook_for(&rig.acme, &["message.cancelled"]).await;
        rig.add_webhook_for(&rig.acme, &["message.delivered"]).await;
        rig.add_webhook_for(&rig.globex, &["*"]).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({ "to": ["a@gmail.test", "b@gmail.test"] })).await;
        key.cancel_for(&id, json!(["a@gmail.test"])).await.is_ok();
        let WebhookOutboxItem { endpoint_id, event_type, payload_json, .. } = only(rig.webhook_calls().await);
        assert_eq!((endpoint_id, event_type.as_str()), (watching.id, "message.cancelled"));
        let payload: Value = serde_json::from_str(&payload_json).expect("the payload is JSON");
        assert_eq!(payload["type"], "message.cancelled");
        let data = &payload["data"];
        assert_eq!(data["message_id"], id);
        assert_eq!(data["recipient"], "a@gmail.test");
        assert_eq!(data["from"], "noreply@example.com");
        assert_eq!(data["attempt"], 0);
    }

    async fn a_recipient_held_by_a_storage_switch_is_reported_as_held(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.sent(json!({})).await;
        assert_eq!(rig.transfer.hold_queue(ids::new_id()).await.expect("the queue is held"), 1);
        let answer = key.cancel(&id).await.is_problem(ErrorCode::Conflict);
        assert_eq!(answer["transferHeld"], json!(["alex@gmail.test"]));
        assert_eq!(answer["inFlight"], json!([]));
        let detail = answer.string("detail");
        assert!(detail.contains("switch") && !detail.contains("being delivered"), "{detail}");
    }

    async fn a_pending_domain_does_not_hide_its_messages(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        rig.save_domain(domain_of(&rig.acme, "later.test", DomainStatus::Verified)).await;
        let id = key.sent(json!({ "from": "a@later.test" })).await;
        let domain = rig.config.find_domain("later.test").await.expect("the domains are readable");
        let failed = Domain { status: DomainStatus::Failed, ..domain.expect("the domain exists") };
        rig.save_domain(failed).await;
        key.message(&id).await.is_ok();
    }
}
