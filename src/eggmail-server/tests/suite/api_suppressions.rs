use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::SuppressionReason;
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, texts_of};

const SUPPRESSIONS: &str = "/api/v1/suppressions";

impl Client {
    async fn suppress(&self, address: &str) -> Answer {
        self.post(SUPPRESSIONS, json!({ "address": address })).await
    }

    async fn suppressed(&self) -> Vec<String> {
        let list = self.get(SUPPRESSIONS).await.is_ok();
        texts_of(list.items(), "address").into_iter().map(str::to_owned).collect()
    }

    async fn allow(&self, address: &str) -> Answer {
        self.delete(&format!("{SUPPRESSIONS}/{}", address.replace('@', "%40"))).await
    }
}

on_both_stores! {
    async fn an_address_is_added_listed_and_removed(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        assert!(key.suppressed().await.is_empty());
        let body = json!({ "address": "  Bounce@Example.ORG ", "reason": "manual" });
        let added = key.post(SUPPRESSIONS, body).await.is_created();
        let expected = json!({
            "address": "bounce@example.org",
            "reason": "manual",
            "createdAt": "2026-10-12T12:30:00.000Z",
            "source": "api:test key",
        });
        assert_eq!(added.json, expected);
        assert_eq!(added.header("Location"), Some("/api/v1/suppressions/bounce%40example.org"));
        let list = key.get(SUPPRESSIONS).await.is_ok();
        assert_eq!(list.json, json!({ "items": [expected], "next_cursor": null }));
        assert!(rig.is_suppressed(&rig.acme, "BOUNCE@example.org").await);

        key.allow("bounce@example.org").await.has_no_content();
        key.allow("bounce@example.org").await.is_problem(ErrorCode::NotFound);
        assert!(!rig.is_suppressed(&rig.acme, "bounce@example.org").await);
    }

    async fn adding_an_address_again_changes_its_reason(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        assert_eq!(key.suppress("x@example.org").await.is_created()["reason"], "manual");
        let again = json!({ "address": "X@example.org", "reason": "complaint" });
        assert_eq!(key.post(SUPPRESSIONS, again).await.is_ok()["reason"], "complaint");
        assert_eq!(key.suppressed().await, ["x@example.org"]);
    }

    async fn every_reason_has_its_own_kind(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for (reason, stored) in [
            ("bounce", SuppressionReason::HardBounce),
            ("complaint", SuppressionReason::Complaint),
            ("manual", SuppressionReason::Manual),
            ("unsubscribe", SuppressionReason::Unsubscribe),
        ] {
            let address = format!("{reason}@example.org");
            key.post(SUPPRESSIONS, json!({ "address": address, "reason": reason })).await.is_created();
            let page = rig.config.suppressions(rig.acme.id, None, 50).await.expect("the list is readable");
            let found = page.items.into_iter().find(|suppression| suppression.address == address);
            assert_eq!(found.expect("the address is listed").reason, stored);
        }

        let list = key.get(SUPPRESSIONS).await.is_ok();
        assert_eq!(texts_of(list.items(), "reason"), ["bounce", "complaint", "manual", "unsubscribe"]);
    }

    async fn every_mistake_in_an_address_is_named(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let both = json!({ "address": "not an address", "reason": "spite" });
        key.post(SUPPRESSIONS, both).await.is_invalid(&["address", "reason"]);
        key.post(SUPPRESSIONS, json!({ "reason": "manual" })).await.is_invalid(&["address"]);
        assert!(key.suppressed().await.is_empty());
    }

    async fn the_list_is_paged_by_address(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let addresses: Vec<_> = (0..7).map(|number| format!("user{number}@example.org")).collect();
        for address in addresses.iter().rev() {
            key.suppress(address).await.is_created();
        }

        let mut seen = Vec::new();
        let mut path = format!("{SUPPRESSIONS}?limit=3");
        for page_size in [3, 3, 1] {
            let page = key.get(&path).await.is_ok();
            assert_eq!(page.items().len(), page_size);
            seen.extend(texts_of(page.items(), "address").into_iter().map(str::to_owned));
            let cursor = page["next_cursor"].as_str().unwrap_or_default().replace('@', "%40");
            path = format!("{SUPPRESSIONS}?limit=3&cursor={cursor}");
            assert_eq!(page["next_cursor"] == Value::Null, page_size == 1);
        }

        assert_eq!(seen, addresses);
        key.get(&format!("{SUPPRESSIONS}?limit=0")).await.is_invalid(&["limit"]);
    }

    async fn every_tenant_has_its_own_list(store) {
        let rig = ApiRig::new(store).await;
        let (key, other_key) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        key.suppress("shared@example.org").await.is_created();
        other_key.suppress("theirs@example.org").await.is_created();
        assert_eq!(key.suppressed().await, ["shared@example.org"]);
        key.allow("theirs@example.org").await.is_problem(ErrorCode::NotFound);
        assert!(rig.is_suppressed(&rig.globex, "theirs@example.org").await);
        assert!(!rig.is_suppressed(&rig.acme, "theirs@example.org").await);
    }

    async fn the_list_needs_its_scope(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.key_with(&rig.acme, &[Scope::Read, Scope::Send]).await;
        key.get(SUPPRESSIONS).await.is_problem(ErrorCode::Forbidden);
        key.suppress("a@b.test").await.is_problem(ErrorCode::Forbidden);
        key.allow("a@b.test").await.is_problem(ErrorCode::Forbidden);
    }
}
