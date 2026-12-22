use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde_json::json;

use crate::api_rig::ApiRig;

on_both_stores! {
    async fn names_in_any_script_are_accepted_and_found_again(store) {
        let rig = ApiRig::new(store).await;
        let (root, alice) = (rig.signed_in("root").await, rig.signed_in("alice").await);
        for name in ["名前の鍵", "מפתח CI", "مفتاح التكامل", "Schlüssel 🔑", "a\u{200e}b\u{200f}c"] {
            let key = json!({ "name": name, "scopes": ["read"] });
            assert_eq!(alice.post("/api/v1/api-keys", key).await.is_created()["name"], name);
            let company = format!("{name} Ltd");
            let tenant = root.post("/api/v1/admin/tenants", json!({ "name": company })).await.is_created();
            assert_eq!(tenant["name"], company);
            let user = json!({ "userName": name, "role": "admin" });
            let user = root.post("/api/v1/admin/users", user).await.is_created();
            rig.anonymous().sign_in(name, user.string("password")).await.is_ok();
        }
    }

    async fn tags_in_any_script_are_found_again(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for tag in ["标签", "תגית", "وسم", "tag 😀"] {
            let id = key.sent(json!({ "tags": [tag] })).await;
            let query = utf8_percent_encode(tag, NON_ALPHANUMERIC);
            let found = key.get(&format!("/api/v1/messages?tag={query}")).await.is_ok();
            assert_eq!(found.items().len(), 1, "{tag}");
            assert_eq!(found.items()[0]["id"], id);
        }
    }

    async fn international_domain_names_are_accepted(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        for name in ["bücher.example", "例え.jp", "xn--fiq228c.example"] {
            alice.post("/api/v1/domains", json!({ "name": name })).await.is_created();
        }
    }
}
