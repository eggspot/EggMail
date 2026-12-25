use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, items_of, texts_of, with_settings};
use crate::stores::{TestStore, only};

const ADMIN_KEYS: &str = "/api/v1/admin/api-keys";
const TENANTS: &str = "/api/v1/admin/tenants";
const USERS: &str = "/api/v1/admin/users";
const DOMAINS: &str = "/api/v1/domains";
const ME: &str = "/api/v1/me";
const NOT_FROM_HERE: &str = "Admin keys are not accepted from here.";

impl Client {
    async fn create_admin_key(&self, name: &str, scopes: Value) -> Answer {
        self.post(ADMIN_KEYS, json!({ "name": name, "scopes": scopes })).await
    }

    async fn is_refused_here(&self) {
        let answer = self.get(TENANTS).await.is_problem(ErrorCode::Forbidden);
        assert_eq!(answer.string("detail"), NOT_FROM_HERE);
    }
}

async fn with_key(store: TestStore, settings: &[(&'static str, &'static str)]) -> Client {
    ApiRig::with(store, with_settings(settings)).await.admin_key_with(&["tenants"]).await
}

on_both_stores! {
    async fn an_admin_key_is_shown_once_and_stored_as_a_digest(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let created = admin.create_admin_key("  Platform ", json!(["domains", "tenants"])).await.is_created();
        let token = created.string("key").to_owned();
        assert!(token.starts_with("egma_") && token.starts_with(created.string("prefix")));
        assert_eq!(created.header("Location"), Some(format!("{ADMIN_KEYS}/{}", created.id()).as_str()));
        assert_eq!((created.string("name"), &created["scopes"]), ("Platform", &json!(["tenants", "domains"])));
        let stored = only(rig.config.admin_api_keys().await.expect("the keys are readable"));
        assert!(!format!("{stored:?}").contains(&token));

        let list = admin.get(ADMIN_KEYS).await.is_ok();
        let listed = only(items_of(&list.json).to_vec());
        assert!(listed["key"].is_null() && listed["lastUsedAt"].is_null());
        let key = rig.anonymous().with_key(&token);
        key.get(TENANTS).await.is_ok();
        let used = admin.get(ADMIN_KEYS).await.is_ok();
        assert!(only(items_of(&used.json).to_vec())["lastUsedAt"].is_string());

        let path = format!("{ADMIN_KEYS}/{}", created.id());
        admin.delete(&path).await.has_no_content();
        admin.delete(&path).await.is_problem(ErrorCode::NotFound);
        key.get(TENANTS).await.is_problem(ErrorCode::Unauthorized);
        assert_eq!(admin.get(ADMIN_KEYS).await.is_ok().json, json!([]));
        let logged = rig.logged();
        for action in ["created", "revoked"] {
            let line = format!("Information api: Admin key {action}: actor root, key {}", created.id());
            assert!(logged.iter().any(|logged| logged.starts_with(&line)), "{logged:?}");
        }

        assert!(!logged.iter().any(|line| line.contains(&token)));
    }

    async fn an_invalid_admin_key_names_the_field(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        for (name, scopes, fields) in [
            ("", json!([]), ["name", "scopes"].as_slice()),
            ("x", json!(["root"]), &["scopes"]),
            ("x", json!(["tenants", "nothing"]), &["scopes"]),
            (&"n".repeat(81), json!(["tenants"]), &["name"]),
        ] {
            admin.create_admin_key(name, scopes).await.is_invalid(fields);
        }

        admin.post(ADMIN_KEYS, json!({ "name": "x", "scopes": ["users"], "all": true })).await.is_invalid(&["all"]);
        for _ in 0..100 {
            rig.add_admin_key(&["usage"]).await;
        }

        admin.create_admin_key("one too many", json!(["usage"])).await.is_invalid(&["name"]);
    }

    async fn an_admin_key_works_in_the_tenant_it_names(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.admin_key_with(&["domains"]).await;
        key.get(DOMAINS).await.is_invalid(&["X-Tenant-Id"]);
        key.clone().acting_for(ids::new_id()).get(DOMAINS).await.is_problem(ErrorCode::NotFound);
        rig.suspend(&rig.globex).await;
        for (tenant, domain) in [(&rig.acme, "example.com"), (&rig.globex, "globex.test")] {
            let list = key.clone().acting_for(tenant.id).get(DOMAINS).await.is_ok();
            assert_eq!(texts_of(items_of(&list.json), "name"), [domain]);
        }

        key.acting_for(rig.acme.id).get("/api/v1/webhooks").await.is_problem(ErrorCode::Forbidden);
    }

    async fn an_admin_key_never_touches_an_administrator(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.admin_key_with(&["users"]).await;
        let list = key.get(USERS).await.is_ok();
        assert_eq!(texts_of(items_of(&list.json), "userName"), ["alice", "bob"]);

        let before = rig.user("root").await;
        let root = format!("{USERS}/{}", ids::compact(before.id));
        key.get(&root).await.is_problem(ErrorCode::NotFound);
        key.patch(&root, json!({ "enabled": false })).await.is_problem(ErrorCode::NotFound);
        key.delete(&root).await.is_problem(ErrorCode::NotFound);
        key.post(&format!("{root}/reset-password"), json!({})).await.is_problem(ErrorCode::NotFound);
        let login = format!("{root}/external-logins/platform");
        key.put(&login, json!({ "subject": "me" })).await.is_problem(ErrorCode::NotFound);
        assert_eq!(rig.user("root").await, before);

        let body = json!({ "userName": "second", "role": "admin" });
        key.post(USERS, body).await.is_problem(ErrorCode::Forbidden);
        let alice = format!("{USERS}/{}", ids::compact(rig.user("alice").await.id));
        key.patch(&alice, json!({ "role": "admin" })).await.is_problem(ErrorCode::Forbidden);
        assert_eq!(key.patch(&alice, json!({ "enabled": false })).await.is_ok()["enabled"], false);
        let line = "Information api: Dashboard user updated: actor admin key platform, ";
        assert!(rig.logged().iter().any(|logged| logged.starts_with(line)));
    }
}

on_sqlite_store! {
    async fn an_admin_key_says_what_it_is(store) {
        let rig = ApiRig::new(store).await;
        let me = rig.admin_key_with(&["users", "mailboxes"]).await.get(ME).await.is_ok();
        let expected = json!({
            "user": "platform",
            "userId": null,
            "role": "admin_key",
            "tenantId": null,
            "tenantName": null,
            "csrfToken": null,
            "authenticatedBy": "api_key",
            "scopes": ["mailboxes", "users"],
            "mustChangePassword": false,
            "mustSetUpSecondFactor": false,
            "hasPassword": false,
            "isCompanyAdmin": false,
        });
        assert_eq!(me.json, expected);
    }

    async fn an_admin_key_comes_directly_from_a_private_network(store) {
        let key = with_key(store, &[]).await;
        for address in ["127.0.0.1", "10.42.0.7", "192.168.1.5", "::1", "fd00::5"] {
            key.clone().at_address(address).get(TENANTS).await.is_ok();
        }

        for address in ["203.0.113.9", "2001:db8::1"] {
            key.clone().at_address(address).is_refused_here().await;
        }

        for header in ["X-Forwarded-For", "Forwarded"] {
            key.clone().with(header, "10.0.0.1").is_refused_here().await;
        }
    }

    async fn the_networks_of_admin_keys_can_be_chosen(store) {
        let key = with_key(store, &[("Api:AdminKeyAllowedNetworks", "203.0.113.0/24")]).await;
        key.clone().at_address("203.0.113.9").get(TENANTS).await.is_ok();
        key.is_refused_here().await;
    }

    async fn an_admin_key_works_only_on_its_own_port_when_there_is_one(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:AdminKeyPort", "8099")])).await;
        let key = rig.admin_key_with(&["tenants"]).await;
        key.is_refused_here().await;
        key.clone().on_admin_key_port().get(TENANTS).await.is_ok();
        key.on_admin_key_port().at_address("203.0.113.9").is_refused_here().await;
        rig.signed_in("root").await.get(TENANTS).await.is_ok();
        rig.acme_key().await.get(DOMAINS).await.is_ok();
    }

    async fn a_refusal_of_the_place_does_not_tell_whether_the_key_exists(store) {
        let rig = ApiRig::new(store).await;
        let unknown = rig.anonymous().with_key(&format!("egma_AAAAAAAA_{}", "A".repeat(43)));
        unknown.clone().at_address("203.0.113.9").is_refused_here().await;
        unknown.get(TENANTS).await.is_problem(ErrorCode::Unauthorized);
    }
}
