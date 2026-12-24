use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::ids;
use eggmail_core::secrets::{SecretProtector as _, SecretPurpose};
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{Tenant, WebhookAttempt, WebhookAttemptResult, WebhookEndpoint, WebhookOutboxItem};
use eggmail_testkit::PlainSecrets;
use eggmail_webhooks::{AllowedNetworks as _, SigningSecret, sign};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_rig::{Answer, ApiRig, Client, items_of, one_with, text_of, texts_of, with_settings};
use crate::stores::{MINUTE, START, only};

const WEBHOOKS: &str = "/api/v1/webhooks";
const SETTINGS: &str = "/api/v1/settings";
const NETWORKS: &str = "Webhooks:AllowedNetworks";
const URL: &str = "https://hooks.acme.example/eggmail";

fn finished(item: &WebhookOutboxItem, status: u16, milliseconds: u64) -> WebhookAttempt {
    WebhookAttempt {
        outbox_id: item.id,
        at: item.created_at,
        status_code: Some(status),
        duration: Duration::from_millis(milliseconds),
        error_class: None,
        response_snippet: Some("ok".to_owned()),
        event_type: None,
    }
}

impl ApiRig {
    async fn endpoint(&self, id: &str) -> WebhookEndpoint {
        let id = id.parse().expect("an id");
        let endpoint = self.config.webhook_endpoint(id).await.expect("the endpoints are readable");
        endpoint.expect("the endpoint is stored")
    }

    async fn endpoints_of(&self, tenant: &Tenant) -> Vec<WebhookEndpoint> {
        self.config.webhook_endpoints(Some(tenant.id)).await.expect("the endpoints are readable")
    }

    async fn secrets_of(&self, id: &str) -> Vec<String> {
        let endpoint = self.endpoint(id).await;
        let secrets = PlainSecrets.unprotect(&endpoint.secret_protected, SecretPurpose::WebhookSecret);
        let secrets = String::from_utf8(secrets.expect("the secret can be read")).expect("a secret is text");
        secrets.split(' ').map(str::to_owned).collect()
    }

    async fn finish(&self, item: &WebhookOutboxItem, attempt: WebhookAttempt, result: WebhookAttemptResult) {
        self.webhooks.complete(item.id, &attempt, result).await.expect("the attempt is recorded");
    }
}

impl Client {
    async fn add_webhook(&self, url: &str, event_types: Value) -> Answer {
        self.post(WEBHOOKS, json!({ "url": url, "event_types": event_types })).await
    }

    async fn webhook(&self) -> Answer {
        self.add_webhook(URL, json!(["message.delivered", "message.bounced"])).await.is_created()
    }

    async fn show_webhook(&self, id: &str) -> Answer {
        self.get(&format!("{WEBHOOKS}/{id}")).await
    }

    async fn change_webhook(&self, id: &str, body: Value) -> Answer {
        self.patch(&format!("{WEBHOOKS}/{id}"), body).await
    }

    async fn rotate_secret(&self, id: &str) -> Answer {
        self.post_nothing(&format!("{WEBHOOKS}/{id}/rotate-secret")).await
    }

    async fn drop_previous_secret(&self, id: &str) -> Answer {
        self.delete(&format!("{WEBHOOKS}/{id}/previous-secret")).await
    }

    async fn test_webhook(&self, id: &str) -> Answer {
        self.post_nothing(&format!("{WEBHOOKS}/{id}/test")).await
    }

    async fn attempts(&self, id: &str) -> Answer {
        self.get(&format!("{WEBHOOKS}/{id}/attempts")).await
    }

    async fn replay(&self, outbox_id: &str) -> Answer {
        self.post_nothing(&format!("/api/v1/webhook-events/{outbox_id}/replay")).await
    }

    async fn allow_networks(&self, networks: &str) -> Answer {
        self.put(SETTINGS, json!({ "values": { NETWORKS: networks } })).await
    }
}

on_both_stores! {
    async fn a_new_endpoint_shows_its_secret_once(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let types = json!(["message.delivered", "message.bounced", "message.delivered"]);
        let created = key.add_webhook(&format!(" {URL} "), types).await.is_created();
        let (id, secret) = (created.id(), created.string("secret"));
        assert_eq!(created.header("Location"), Some(format!("{WEBHOOKS}/{id}").as_str()));
        let random = STANDARD.decode(secret.strip_prefix("whsec_").expect("a prefix")).expect("base64");
        assert_eq!(random.len(), 24);
        let mut expected = json!({
            "id": id,
            "url": URL,
            "event_types": ["message.delivered", "message.bounced"],
            "enabled": true,
            "disabledReason": null,
            "disabledAt": null,
            "createdAt": "2026-10-12T12:30:00.000Z",
            "secretRotationPending": false,
            "secret": secret,
        });
        assert_eq!(created.json, expected);
        assert_eq!(rig.secrets_of(&id).await, [secret]);

        expected.as_object_mut().expect("an object").remove("secret");
        assert_eq!(key.show_webhook(&id).await.is_ok().json, expected);
        assert_eq!(key.get(WEBHOOKS).await.is_ok().json, json!([expected]));
    }

    async fn an_unsafe_url_is_refused(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for (url, reason) in [
            ("http://hooks.example.com/x", "https"),
            ("https://localhost/x", "host"),
            ("https://127.0.0.1/x", "non-public"),
            ("https://10.1.2.3/x", "non-public"),
            ("https://192.168.0.5/x", "non-public"),
            ("https://169.254.169.254/latest/meta-data", "non-public"),
            ("https://[::1]/x", "non-public"),
            ("https://[fd00::1]/x", "non-public"),
            ("https://user:secret@hooks.example.com/x", "Credentials"),
            ("ftp://hooks.example.com/x", "https"),
            ("not-a-url", "valid"),
            ("not a url", "Enter a full https:// URL"),
            ("", "valid"),
        ] {
            let refused = key.add_webhook(url, json!(["message.delivered"])).await.is_invalid(&["url"]);
            assert!(text_of(&refused["errors"][0]["message"]).contains(reason), "{url}: {refused:?}");
        }

        assert!(rig.endpoints_of(&rig.acme).await.is_empty());
    }

    async fn only_an_administrator_allows_internal_addresses(store) {
        let rig = ApiRig::new(store).await;
        let (key, other_key) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        let types = || json!(["message.delivered"]);
        let internal = "https://10.0.0.5/hook";
        key.add_webhook(internal, types()).await.is_invalid(&["url"]);

        let alice = rig.signed_in("alice").await;
        let refused = alice.allow_networks("10.0.0.0/8").await.is_invalid(&[NETWORKS]);
        assert!(text_of(&refused["errors"][0]["message"]).contains("administrator"));
        assert_eq!(one_with(&alice.get(SETTINGS).await.is_ok()["items"], "key", NETWORKS)["locked"], true);

        let admin = rig.admin_of(&rig.acme).await;
        let refused = admin.allow_networks("10.0.0.0/8, banana").await.is_invalid(&[NETWORKS]);
        assert!(text_of(&refused["errors"][0]["message"]).contains("banana"));
        let changed = admin.allow_networks("10.0.0.0/8, fd00::/8").await.is_ok();
        let item = one_with(&changed["items"], "key", NETWORKS);
        assert_eq!((&item["locked"], &item["value"]), (&json!(false), &json!("10.0.0.0/8, fd00::/8")));

        key.add_webhook(internal, types()).await.is_created();
        key.add_webhook("https://172.16.0.9/hook", types()).await.is_invalid(&["url"]);
        other_key.add_webhook(internal, types()).await.is_invalid(&["url"]);
        let networks = &rig.server.api.webhook_networks;
        assert_eq!(networks.of_tenant(rig.acme.id).await.len(), 2);
        assert!(networks.of_tenant(rig.globex.id).await.is_empty());
    }

    async fn the_operator_can_allow_http(store) {
        let rig = ApiRig::with(store, with_settings(&[("Webhooks:AllowHttp", "true")])).await;
        let key = rig.acme_key().await;
        key.add_webhook("http://hooks.example.com/x", json!(["*"])).await.is_created();
        key.add_webhook("http://127.0.0.1/x", json!(["*"])).await.is_invalid(&["url"]);
    }

    async fn event_types_are_known_names(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for unknown in [
            json!([]),
            json!(["message.exploded"]),
            json!(["message.delivered", "nope"]),
            json!(["inbound.message.received"]),
        ] {
            key.add_webhook(URL, unknown).await.is_invalid(&["event_types"]);
        }

        key.post(WEBHOOKS, json!({ "url": URL })).await.is_invalid(&["event_types"]);
        for known in [
            json!(["*"]),
            json!(["webhook.test", "message.complained", "webhook.endpoint.disabled"]),
            json!(["inbound.action.failed"]),
        ] {
            key.add_webhook(URL, known).await.is_created();
        }
    }

    async fn an_endpoint_can_be_changed(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.webhook().await.id();
        let body = json!({ "url": "https://new.acme.example/hook", "event_types": ["message.complained"] });
        let changed = key.change_webhook(&id, body).await.is_ok();
        assert_eq!(changed["url"], "https://new.acme.example/hook");
        assert_eq!(changed["event_types"], json!(["message.complained"]));

        let disabled = key.change_webhook(&id, json!({ "enabled": false })).await.is_ok();
        assert_eq!(disabled["enabled"], false);
        assert_eq!(disabled["disabledAt"], "2026-10-12T12:30:00.000Z");
        assert!(disabled["disabledReason"].is_string());
        assert_eq!(disabled["url"], "https://new.acme.example/hook");
        key.test_webhook(&id).await.is_problem(ErrorCode::Conflict);
        let enabled = key.change_webhook(&id, json!({ "enabled": true })).await.is_ok();
        assert_eq!((&enabled["disabledReason"], &enabled["disabledAt"]), (&Value::Null, &Value::Null));

        key.change_webhook(&id, json!({ "url": "http://insecure.example.com" })).await.is_invalid(&["url"]);
        key.change_webhook(&id, json!({ "secret": "x" })).await.is_invalid(&["secret"]);
        assert_eq!(rig.secrets_of(&id).await.len(), 1);
    }

    async fn a_deleted_endpoint_is_gone(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.webhook().await.id();
        key.delete(&format!("{WEBHOOKS}/{id}")).await.has_no_content();
        key.show_webhook(&id).await.is_problem(ErrorCode::NotFound);
        assert_eq!(key.get(WEBHOOKS).await.is_ok().json, json!([]));
    }

    async fn the_old_secret_signs_until_it_is_removed(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let created = key.webhook().await;
        let (id, first) = (created.id(), created.string("secret"));
        let rotated = key.rotate_secret(&id).await.is_ok();
        let second = rotated.string("secret");
        assert_eq!(rotated["secretRotationPending"], true);
        assert_eq!(rig.secrets_of(&id).await, [second, first]);
        assert_eq!(key.show_webhook(&id).await.is_ok()["secretRotationPending"], true);

        let secret_of = |text: &str| SigningSecret::parse(text).expect("a signing secret");
        let signed_with = |secrets: &[&str]| {
            let secrets: Vec<_> = secrets.iter().map(|secret| secret_of(secret)).collect();
            sign("msg_1", rig.now().unix_timestamp(), b"{}", &secrets)
        };
        let signatures = signed_with(&[second, first]);
        for secret in [first, second] {
            assert!(signatures.split(' ').any(|signature| signature == signed_with(&[secret])));
        }

        let rotated_again = key.rotate_secret(&id).await.is_ok();
        let third = rotated_again.string("secret");
        assert_eq!(rig.secrets_of(&id).await, [third, second], "two secrets sign at most");
        key.drop_previous_secret(&id).await.has_no_content();
        assert_eq!(rig.secrets_of(&id).await, [third]);
        assert_eq!(key.show_webhook(&id).await.is_ok()["secretRotationPending"], false);
        key.drop_previous_secret(&id).await.is_problem(ErrorCode::NotFound);
    }

    async fn a_test_event_goes_to_its_endpoint_only(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.add_webhook(URL, json!(["message.bounced"])).await.is_created().id();
        key.add_webhook("https://other.acme.example/hook", json!(["*"])).await.is_created();
        let queued = key.test_webhook(&id).await.is_accepted();
        assert_eq!(queued["status"], "queued");
        let call = only(rig.webhook_calls().await);
        assert_eq!(ids::compact(call.id), queued.string("outboxId"));
        assert_eq!(ids::compact(call.endpoint_id), id);
        assert_eq!(call.event_type, "webhook.test");
        let payload: Value = serde_json::from_str(&call.payload_json).expect("the payload is JSON");
        assert_eq!(payload["type"], "webhook.test");
        assert_eq!(payload["id"], format!("evt_{}", ids::compact(call.event_id)));
        assert_eq!(payload["timestamp"], "2026-10-12T12:30:00.000Z");
        assert_eq!(payload["data"]["endpoint_id"], id.as_str());
    }

    async fn attempts_are_listed_and_a_finished_event_can_be_sent_again(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let id = key.webhook().await.id();
        let queued = key.test_webhook(&id).await.is_accepted();
        let outbox_id = queued.string("outboxId");
        assert_eq!(key.attempts(&id).await.is_ok().json, json!([]));
        key.replay(outbox_id).await.is_problem(ErrorCode::NotFound);

        let item = only(rig.webhook_calls().await);
        let failure = WebhookAttempt {
            error_class: Some("http_5xx".to_owned()),
            response_snippet: Some("<html>Internal Server Error</html>".to_owned()),
            ..finished(&item, 500, 1210)
        };
        rig.finish(&item, failure, WebhookAttemptResult::Failed).await;
        rig.pass(MINUTE);
        let success = WebhookAttempt { at: rig.now(), ..finished(&item, 200, 80) };
        rig.finish(&item, success, WebhookAttemptResult::Delivered).await;

        let attempts = key.attempts(&id).await.is_ok();
        let unix_milliseconds = |minutes: i64| (START.unix_timestamp() + 60 * minutes) * 1000;
        let expected = json!([
            {
                "id": format!("{outbox_id}-{}", unix_milliseconds(1)),
                "outboxId": outbox_id,
                "eventType": "webhook.test",
                "at": "2026-10-12T12:31:00.000Z",
                "status": 200,
                "durationMs": 80,
                "errorClass": null,
                "snippet": "ok",
            },
            {
                "id": format!("{outbox_id}-{}", unix_milliseconds(0)),
                "outboxId": outbox_id,
                "eventType": "webhook.test",
                "at": "2026-10-12T12:30:00.000Z",
                "status": 500,
                "durationMs": 1210,
                "errorClass": "http_5xx",
                "snippet": "<html>Internal Server Error</html>",
            },
        ]);
        assert_eq!(attempts.json, expected);
        let newest = key.get(&format!("{WEBHOOKS}/{id}/attempts?limit=1")).await.is_ok();
        assert_eq!(items_of(&newest.json), &items_of(&expected)[..1]);
        key.get(&format!("{WEBHOOKS}/{id}/attempts?limit=500")).await.is_invalid(&["limit"]);

        assert_eq!(key.replay(outbox_id).await.is_accepted()["outboxId"], outbox_id);
        assert_eq!(only(rig.webhook_calls().await).id, item.id);
        key.replay(&ids::compact(ids::new_id())).await.is_problem(ErrorCode::NotFound);
    }

    async fn endpoints_of_another_tenant_are_unknown(store) {
        let rig = ApiRig::new(store).await;
        let (key, other_key) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        let mine = key.webhook().await.id();
        let theirs = other_key.webhook().await.id();
        assert_eq!(texts_of(items_of(&key.get(WEBHOOKS).await.is_ok().json), "id"), [&mine]);
        for id in [theirs.as_str(), "not-an-id"] {
            key.show_webhook(id).await.is_problem(ErrorCode::NotFound);
            key.change_webhook(id, json!({ "enabled": false })).await.is_problem(ErrorCode::NotFound);
            key.rotate_secret(id).await.is_problem(ErrorCode::NotFound);
            key.drop_previous_secret(id).await.is_problem(ErrorCode::NotFound);
            key.test_webhook(id).await.is_problem(ErrorCode::NotFound);
            key.attempts(id).await.is_problem(ErrorCode::NotFound);
            key.delete(&format!("{WEBHOOKS}/{id}")).await.is_problem(ErrorCode::NotFound);
        }

        assert!(rig.endpoint(&theirs).await.enabled);
        assert_eq!(rig.secrets_of(&theirs).await.len(), 1);
        let queued = other_key.test_webhook(&theirs).await.is_accepted();
        let item = only(rig.webhook_calls().await);
        rig.finish(&item, finished(&item, 200, 5), WebhookAttemptResult::Delivered).await;
        key.replay(queued.string("outboxId")).await.is_problem(ErrorCode::NotFound);
    }

    async fn the_number_of_endpoints_is_limited(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:MaxWebhooksPerTenant", "1")])).await;
        let key = rig.acme_key().await;
        key.webhook().await;
        key.add_webhook("https://two.example.com/x", json!(["*"])).await.is_invalid(&["url"]);
        assert_eq!(rig.endpoints_of(&rig.acme).await.len(), 1);
    }

    async fn webhooks_need_their_scope(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.key_with(&rig.acme, &[Scope::Read, Scope::Send]).await;
        key.get(WEBHOOKS).await.is_problem(ErrorCode::Forbidden);
        key.replay(&ids::compact(Uuid::nil())).await.is_problem(ErrorCode::Forbidden);
    }
}
