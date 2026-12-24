use eggmail_core::ids;
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::{
    Domain, DomainStatus, InboundActionKind, InboundMatchKind, InboundRoute, WebhookEndpoint,
};
use http::Method;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::api_inbound_settings::inbound_of;
use crate::api_rig::{Answer, ApiRig, ApiSetup, Client, items_of, text_of, texts_of, with_settings};
use crate::inbound_rig::{RouteTo, route};
use crate::stores::TestStore;

const SUBSCRIBED: &str = "inbound.action.failed";

struct RouteRig {
    api: ApiRig,
    domain: Domain,
    key: Client,
    inbound: String,
    routes: String,
}

impl RouteRig {
    async fn new(store: TestStore) -> Self {
        Self::with(store, ApiSetup::default()).await
    }

    async fn with(store: TestStore, setup: ApiSetup) -> Self {
        let api = ApiRig::with(store, setup).await;
        let domain = api.domain_of(&api.acme).await;
        let key = api.acme_key().await;
        let inbound = inbound_of(&domain);
        let routes = format!("{inbound}/routes");
        Self { api, domain, key, inbound, routes }
    }

    async fn enable(&self) {
        self.key.patch(&self.inbound, json!({ "enabled": true })).await.is_ok();
    }

    async fn add(&self, route: Value) -> Answer {
        self.key.post(&self.routes, route).await
    }

    async fn forward_to(&self, addresses: &[&str]) -> Answer {
        self.add(forward_everything(addresses)).await
    }

    async fn probe(&self, address: &str) -> Answer {
        self.key.get(&format!("{}/match?address={address}", self.routes)).await
    }

    async fn reply_to(&self, address: &str) -> String {
        self.probe(address).await.is_ok().string("reply").to_owned()
    }

    async fn is_now(&self, status: DomainStatus) {
        self.api.save_domain(Domain { status, ..self.domain.clone() }).await;
    }

    async fn stored_routes(&self) -> Vec<InboundRoute> {
        self.api.config.inbound_routes(self.domain.id).await.expect("the routes are readable")
    }

    async fn endpoint(&self) -> WebhookEndpoint {
        self.api.add_webhook_for(&self.api.acme, &[SUBSCRIBED]).await
    }
}

fn everything(action: &str) -> Value {
    json!({ "name": "rest", "order": 1000, "match": { "kind": "catch_all" }, "action": { "kind": action } })
}

fn everything_to_webhook(endpoint_id: Uuid) -> Value {
    let action = json!({ "kind": "webhook", "webhookEndpointId": ids::compact(endpoint_id) });
    json!({ "match": { "kind": "catch_all" }, "action": action })
}

fn forward_everything(addresses: &[&str]) -> Value {
    json!({ "match": { "kind": "catch_all" }, "action": { "kind": "forward", "forwardTo": addresses } })
}

fn stored_for(local_part: &str) -> Value {
    json!({ "match": { "kind": "address", "localPart": local_part }, "action": { "kind": "store" } })
}

on_both_stores! {
    async fn routes_are_created_listed_in_their_order_changed_and_deleted(store) {
        let rig = RouteRig::new(store).await;
        let endpoint = ids::compact(rig.endpoint().await.id);
        let last = rig.add(everything("discard")).await.is_created();
        assert_eq!(last.header("Location"), Some(format!("{}/{}", rig.routes, last.id()).as_str()));
        assert_eq!(last["action"]["kind"], "discard");
        assert_eq!(last["match"], json!({ "kind": "catch_all", "localPart": null, "plusAddressing": false }));

        let billing = json!({
            "name": "billing",
            "order": 10,
            "match": { "kind": "wildcard", "localPart": "billing-*", "plusAddressing": true },
            "action": { "kind": "webhook", "webhookEndpointId": endpoint, "webhookFormat": "raw_mime" },
        });
        let billing = rig.add(billing).await.is_created();
        assert_eq!(billing["action"]["webhookFormat"], "raw_mime");
        assert_eq!(billing["match"]["plusAddressing"], true);

        let support = json!({
            "name": "support",
            "order": 20,
            "match": { "kind": "address", "localPart": "support" },
            "action": { "kind": "forward", "forwardTo": ["a@example.org", "b@example.org"] },
        });
        let support = rig.add(support).await.is_created();
        assert_eq!(support["action"]["forwardTo"], json!(["a@example.org", "b@example.org"]));
        let list = rig.key.get(&rig.routes).await.is_ok();
        assert_eq!(texts_of(items_of(&list.json), "name"), ["billing", "support", "rest"]);

        let path = format!("{}/{}", rig.routes, billing.id());
        let invoices = json!({ "kind": "address", "localPart": "invoices" });
        let change = json!({ "name": "invoices", "enabled": false, "match": invoices });
        let changed = rig.key.patch(&path, change).await.is_ok();
        assert_eq!(changed["name"], "invoices");
        assert_eq!(changed["enabled"], false);
        assert_eq!(changed["match"], json!({ "kind": "address", "localPart": "invoices", "plusAddressing": false }));
        assert_eq!(changed["action"], billing["action"]);
        assert_eq!(changed["order"], 10);
        assert_eq!(rig.key.get(&path).await.is_ok().json, changed.json);

        rig.key.delete(&path).await.has_no_content();
        rig.key.get(&path).await.is_problem(ErrorCode::NotFound);
        rig.key.delete(&path).await.is_problem(ErrorCode::NotFound);
    }

    async fn an_invalid_route_is_refused_with_the_name_of_the_member(store) {
        let rig = RouteRig::new(store).await;
        let invalid = [
            ("match.localPart", r#"{ "match": { "kind": "address" }, "action": { "kind": "store" } }"#),
            (
                "match.localPart",
                r#"{ "match": { "kind": "catch_all", "localPart": "x" }, "action": { "kind": "store" } }"#,
            ),
            (
                "match.localPart",
                r#"{ "match": { "kind": "address", "localPart": "Upper" }, "action": { "kind": "store" } }"#,
            ),
            (
                "match.localPart",
                r#"{ "match": { "kind": "address", "localPart": "a*b" }, "action": { "kind": "store" } }"#,
            ),
            (
                "match.localPart",
                r#"{ "match": { "kind": "wildcard", "localPart": "plain" }, "action": { "kind": "store" } }"#,
            ),
            ("match.kind", r#"{ "match": { "kind": "nonsense" }, "action": { "kind": "store" } }"#),
            ("action.kind", r#"{ "match": { "kind": "catch_all" }, "action": { "kind": "nonsense" } }"#),
            ("action.kind", r#"{ "match": { "kind": "catch_all" }, "action": { "kind": "gateway" } }"#),
            ("action.webhookEndpointId", r#"{ "match": { "kind": "catch_all" }, "action": { "kind": "webhook" } }"#),
            ("action.forwardTo", r#"{ "match": { "kind": "catch_all" }, "action": { "kind": "forward" } }"#),
            (
                "action.forwardTo[1]",
                r#"{ "match": { "kind": "catch_all" },
                     "action": { "kind": "forward", "forwardTo": ["a@example.org", "nope"] } }"#,
            ),
            (
                "action.forwardTo",
                r#"{ "match": { "kind": "catch_all" },
                     "action": { "kind": "store", "forwardTo": ["a@example.org"] } }"#,
            ),
            (
                "action.webhookFormat",
                r#"{ "match": { "kind": "catch_all" }, "action": { "kind": "store", "webhookFormat": "xml" } }"#,
            ),
            ("order", r#"{ "order": -3, "match": { "kind": "catch_all" }, "action": { "kind": "store" } }"#),
            ("match", r#"{ "action": { "kind": "store" } }"#),
            ("action", r#"{ "match": { "kind": "catch_all" } }"#),
        ];
        for (field, body) in invalid {
            rig.key.send_json(Method::POST, &rig.routes, body).await.is_invalid(&[field]);
        }

        assert!(rig.stored_routes().await.is_empty());
    }

    async fn a_webhook_route_needs_an_endpoint_of_the_same_tenant(store) {
        let rig = RouteRig::new(store).await;
        let theirs = rig.api.add_webhook_for(&rig.api.globex, &[SUBSCRIBED]).await;
        for endpoint_id in [theirs.id, ids::new_id()] {
            rig.add(everything_to_webhook(endpoint_id)).await.is_invalid(&["action.webhookEndpointId"]);
        }
    }

    async fn the_number_of_routes_per_domain_is_limited(store) {
        let rig = RouteRig::with(store, with_settings(&[("Api:MaxInboundRoutesPerDomain", "2")])).await;
        for local_part in ["u0", "u1"] {
            rig.add(stored_for(local_part)).await.is_created();
        }

        let refused = rig.add(everything("store")).await.is_problem(ErrorCode::Conflict);
        assert_eq!(refused["reason"], "route_limit");
        assert_eq!(refused["limit"], 2);
        assert!(refused.string("detail").contains("At most 2 routes"), "{refused:?}");
    }

    async fn a_route_of_another_domain_or_tenant_is_not_found(store) {
        let rig = RouteRig::new(store).await;
        let second = rig.api.add_domain(&rig.api.acme, "second.example", DomainStatus::Verified).await;
        let id = rig.add(everything("store")).await.is_created().id();
        let (path, elsewhere) = (format!("{}/{id}", rig.routes), format!("{}/routes/{id}", inbound_of(&second)));
        let other_key = rig.api.key_of(&rig.api.globex).await;
        let change = json!({ "name": "mine now" });
        for answer in [
            rig.key.get(&elsewhere).await,
            rig.key.patch(&elsewhere, change.clone()).await,
            rig.key.delete(&elsewhere).await,
            other_key.get(&path).await,
            other_key.patch(&path, change).await,
            other_key.delete(&path).await,
            rig.key.get(&format!("{}/not-an-id", rig.routes)).await,
        ] {
            answer.is_problem(ErrorCode::NotFound);
        }

        assert_eq!(rig.stored_routes().await.len(), 1);
    }

    async fn a_forward_route_warns_while_the_spf_record_of_the_domain_is_not_correct(store) {
        let rig = RouteRig::new(store).await;
        let forward = rig.forward_to(&["a@example.org"]).await.is_created();
        assert_eq!(forward["warnings"][0]["code"], "spf_not_ok");
        let stored = rig.add(everything("store")).await.is_created();
        assert!(stored.json.get("warnings").is_none());
    }

    async fn deleting_a_domain_deletes_its_routes(store) {
        let rig = RouteRig::new(store).await;
        rig.add(everything("store")).await.is_created();
        let domain = format!("/api/v1/domains/{}", ids::compact(rig.domain.id));
        rig.key.delete(&domain).await.has_no_content();
        assert!(rig.stored_routes().await.is_empty());
    }

    async fn the_route_test_answers_what_a_sender_would_be_told(store) {
        let rig = RouteRig::new(store).await;
        let off = rig.probe("support@example.com").await.is_ok();
        assert_eq!(off["reply"], "550 5.7.1");
        assert_eq!(off["domainEnabled"], false);
        rig.enable().await;
        assert_eq!(rig.reply_to("support@example.com").await, "550 5.1.1");

        let matching = json!({ "kind": "address", "localPart": "support", "plusAddressing": true });
        let support = json!({ "name": "support", "order": 10, "match": matching, "action": { "kind": "store" } });
        rig.add(support).await.is_created();
        let mut disabled = stored_for("other");
        disabled["enabled"] = json!(false);
        rig.add(disabled).await.is_created();
        let found = rig.probe("Support%2Bbilling@Example.COM").await.is_ok();
        assert_eq!(found["reply"], "250");
        assert_eq!(found["route"]["name"], "support");
        assert_eq!(found["address"], "support+billing@example.com");
        let unmatched = rig.probe("other@example.com").await.is_ok();
        assert_eq!(unmatched["reply"], "550 5.1.1");
        assert_eq!(unmatched["route"], Value::Null);

        rig.is_now(DomainStatus::Failed).await;
        assert_eq!(rig.reply_to("support@example.com").await, "450 4.2.1");
        rig.is_now(DomainStatus::TemporaryFailure).await;
        assert_eq!(rig.reply_to("support@example.com").await, "250");
        for address in ["someone@elsewhere.test", "", "not%20an%20address"] {
            rig.probe(address).await.is_invalid(&["address"]);
        }
    }

    async fn a_webhook_endpoint_that_a_route_uses_cannot_be_deleted(store) {
        let rig = RouteRig::new(store).await;
        let endpoint = rig.endpoint().await;
        let route = rig.add(everything_to_webhook(endpoint.id)).await.is_created().id();
        let path = format!("/api/v1/webhooks/{}", ids::compact(endpoint.id));
        let refused = rig.key.delete(&path).await.is_problem(ErrorCode::Conflict);
        assert_eq!(refused["reason"], "webhook_endpoint_in_use");
        assert_eq!(refused["routes"], json!([route]));
        let kept = rig.api.config.webhook_endpoint(endpoint.id).await.expect("the endpoints are readable");
        assert_eq!(kept, Some(endpoint));

        rig.key.delete(&format!("{}/{route}", rig.routes)).await.has_no_content();
        rig.key.delete(&path).await.has_no_content();
    }

    async fn the_store_protects_an_endpoint_that_a_route_got_in_the_meantime(store) {
        let rig = RouteRig::new(store).await;
        let endpoint = rig.endpoint().await;
        let to_webhook = RouteTo {
            order: 1,
            match_kind: InboundMatchKind::CatchAll,
            local_part: None,
            action_kind: InboundActionKind::Webhook,
        };
        let late = route(&rig.api.acme, &rig.domain, to_webhook);
        rig.api.add_route(InboundRoute { webhook_endpoint_id: Some(endpoint.id), ..late }).await;
        let deleted = rig.api.config.delete_webhook_endpoint(rig.api.acme.id, endpoint.id).await;
        assert!(deleted.is_err_and(|error| error.is_conflict()));
    }

    async fn a_forward_cannot_go_to_a_domain_this_server_receives_for(store) {
        let rig = RouteRig::new(store).await;
        let second = rig.api.add_domain(&rig.api.acme, "second.example", DomainStatus::Verified).await;
        rig.enable().await;
        rig.key.patch(&inbound_of(&second), json!({ "enabled": true })).await.is_ok();

        let to_itself = rig.forward_to(&["ok@elsewhere.test", "loop@EXAMPLE.COM"]).await;
        to_itself.is_invalid(&["action.forwardTo[1]"]);
        rig.forward_to(&["someone@second.example"]).await.is_invalid(&["action.forwardTo[0]"]);
        rig.forward_to(&["a@globex.test", "b@elsewhere.test"]).await.is_created();
    }

    async fn a_forward_route_needs_the_send_scope_because_it_sends_what_it_receives(store) {
        let rig = RouteRig::new(store).await;
        rig.api.receive_at(&rig.api.domain_of(&rig.api.globex).await, |_| {}).await;
        let receiver = rig.api.key_with(&rig.api.acme, &[Scope::InboundRead, Scope::InboundWrite]).await;
        let scopes = [Scope::InboundRead, Scope::InboundWrite, Scope::Send];
        let sender = rig.api.key_with(&rig.api.acme, &scopes).await;
        let outside = forward_everything(&["a@elsewhere.test"]);
        let received_here = forward_everything(&["someone@globex.test"]);
        for forward in [&outside, &received_here] {
            receiver.post(&rig.routes, forward.clone()).await.is_problem(ErrorCode::Forbidden);
        }

        sender.post(&rig.routes, received_here).await.is_invalid(&["action.forwardTo[0]"]);
        assert!(rig.stored_routes().await.is_empty());
        receiver.post(&rig.routes, everything("store")).await.is_created();
        let forward = sender.post(&rig.routes, outside).await.is_created().id();
        let renamed = receiver.patch(&format!("{}/{forward}", rig.routes), json!({ "name": "renamed" })).await;
        assert_eq!(text_of(&renamed.is_ok()["name"]), "renamed");
    }
}
