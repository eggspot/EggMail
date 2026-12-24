use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_storage::records::DashboardRole;
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, items_of, texts_of};
use crate::stores::{TestStore, together};

const TENANTS: &str = "/api/v1/admin/tenants";
const USERS: &str = "/api/v1/admin/users";

fn tenant_with(external_id: &str) -> String {
    format!("{TENANTS}/by-external-id/{external_id}")
}

fn login_path(user_id: &str, provider: &str) -> String {
    format!("{USERS}/{user_id}/external-logins/{provider}")
}

async fn platform(store: TestStore) -> (ApiRig, Client) {
    let rig = ApiRig::new(store).await;
    let key = rig.admin_key_with(&["tenants", "users"]).await;
    (rig, key)
}

#[expect(clippy::wrong_self_convention, reason = "the answer is checked and handed on")]
impl Answer {
    #[track_caller]
    fn is_taken(self, reason: &str, owner: &str) {
        let answer = self.is_problem(ErrorCode::Conflict);
        assert_eq!((answer.string("reason"), answer.string("id")), (reason, owner));
    }
}

impl ApiRig {
    fn member(&self, name: &str, external_id: &str) -> Value {
        json!({
            "userName": name,
            "role": "member",
            "tenantId": ids::compact(self.acme.id),
            "externalId": external_id,
        })
    }
}

on_both_stores! {
    async fn a_tenant_is_kept_in_step_by_its_external_id(store) {
        let (rig, key) = platform(store).await;
        key.get(&tenant_with("shop%2F7")).await.is_problem(ErrorCode::NotFound);
        let created = key.put(&tenant_with("shop%2F7"), json!({ "name": "Shop 7" })).await.is_created();
        assert_eq!(created.header("Location"), Some(format!("{TENANTS}/{}", created.id()).as_str()));
        assert_eq!((created.string("externalId"), created.string("slug")), ("shop/7", "shop-7"));
        let shown = key.get(&tenant_with("shop%2F7")).await.is_ok();
        assert_eq!(shown.json, created.json);

        let same = key.put(&tenant_with("shop%2F7"), json!({ "name": "Shop 7" })).await.is_ok();
        assert_eq!(same.json, created.json);
        let suspended = json!({ "name": "Shop Seven", "status": "suspended" });
        let changed = key.put(&tenant_with("shop%2F7"), suspended).await.is_ok();
        assert_eq!((changed.id(), changed.string("name")), (created.id(), "Shop Seven"));
        assert_eq!((changed.string("status"), changed.string("slug")), ("suspended", "shop-7"));
        let renamed = key.put(&tenant_with("shop%2F7"), json!({ "name": "Shop" })).await.is_ok();
        assert_eq!(renamed.string("status"), "suspended");
        assert_eq!(rig.config.tenants().await.expect("the tenants are readable").len(), 3);
    }

    async fn a_tenant_has_a_size_when_the_platform_sets_one(store) {
        let (_rig, key) = platform(store).await;
        let (path, gibibyte) = (tenant_with("7"), 1_i64 << 30);
        let created = key.put(&path, json!({ "name": "Shop", "quotaBytes": gibibyte })).await.is_created();
        assert_eq!(created["quotaBytes"], gibibyte);
        assert_eq!(key.put(&path, json!({ "name": "Shop" })).await.is_ok()["quotaBytes"], gibibyte);
        let by_id = format!("{TENANTS}/{}", created.id());
        let doubled = key.patch(&by_id, json!({ "quotaBytes": 2 * gibibyte })).await.is_ok();
        assert_eq!(doubled["quotaBytes"], 2 * gibibyte);
        let without = key.put(&path, json!({ "name": "Shop", "quotaBytes": null })).await.is_ok();
        assert_eq!(without["quotaBytes"], Value::Null);
        for unusable in [0, -1, 1024 * 1024 - 1, (1_i64 << 50) + 1] {
            let body = json!({ "name": "Shop", "quotaBytes": unusable });
            key.put(&path, body.clone()).await.is_invalid(&["quotaBytes"]);
            key.post(TENANTS, body).await.is_invalid(&["quotaBytes"]);
            key.patch(&by_id, json!({ "quotaBytes": unusable })).await.is_invalid(&["quotaBytes"]);
        }
    }

    async fn tenants_with_an_external_id_may_share_a_name(store) {
        let (_rig, key) = platform(store).await;
        let mut slugs = Vec::new();
        for external_id in ["1", "2", "3"] {
            let body = json!({ "name": "Acme Corp", "externalId": external_id });
            slugs.push(key.post(TENANTS, body).await.is_created().string("slug").to_owned());
        }

        assert_eq!(slugs[0], "acme-corp");
        assert!(slugs[1..].iter().all(|slug| slug.starts_with("acme-corp-")) && slugs[1] != slugs[2], "{slugs:?}");
        key.post(TENANTS, json!({ "name": "Acme Corp" })).await.is_invalid(&["name"]);
    }

    async fn an_external_id_belongs_to_one_tenant(store) {
        let (rig, key) = platform(store).await;
        let first = key.post(TENANTS, json!({ "name": "One", "externalId": "1" })).await.is_created();
        let second = key.post(TENANTS, json!({ "name": "Two", "externalId": "1" })).await;
        second.is_taken("external_id_exists", &first.id());
        let acme = format!("{TENANTS}/{}", ids::compact(rig.acme.id));
        key.patch(&acme, json!({ "externalId": "1" })).await.is_taken("external_id_exists", &first.id());
        assert_eq!(key.patch(&acme, json!({ "externalId": "2" })).await.is_ok()["externalId"], "2");
        assert_eq!(key.patch(&acme, json!({ "name": "Acme" })).await.is_ok()["externalId"], "2");
        assert_eq!(key.patch(&acme, json!({ "externalId": null })).await.is_ok()["externalId"], Value::Null);
        for unusable in ["", " 1", "1 ", "a\u{7}", &"x".repeat(201)] {
            let body = json!({ "name": "New", "externalId": unusable });
            key.post(TENANTS, body).await.is_invalid(&["externalId"]);
        }

        key.put(&tenant_with("%201"), json!({ "status": "gone" })).await.is_invalid(&["externalId", "name", "status"]);
    }

    async fn requests_that_arrive_together_make_one_tenant(store) {
        let (rig, key) = platform(store).await;
        let answers = together((0..8).map(|_| {
            let key = key.clone();
            async move { key.put(&tenant_with("7"), json!({ "name": "Globex" })).await }
        }))
        .await;
        let created = answers.iter().filter(|answer| answer.status == http::StatusCode::CREATED).count();
        assert_eq!(created, 1, "{answers:?}");
        assert!(answers.iter().all(|answer| answer.status.is_success() && answer.id() == answers[0].id()));
        assert_eq!(rig.config.tenants().await.expect("the tenants are readable").len(), 3);
    }

    async fn a_user_is_found_by_its_external_id(store) {
        let (rig, key) = platform(store).await;
        let anna = key.post(USERS, rig.member("anna", "u-1")).await.is_created();
        assert_eq!((anna.string("role"), anna.string("externalId")), ("member", "u-1"));
        assert_eq!(rig.user("anna").await.role, DashboardRole::Member);
        let tenant_id = ids::compact(rig.acme.id);
        for (query, names) in [
            (format!("tenantId={tenant_id}&externalId=u-1"), ["anna"].as_slice()),
            (format!("tenantId={tenant_id}"), &["alice", "anna"]),
            ("externalId=u-1".to_owned(), &["anna"]),
            (format!("tenantId={}&externalId=u-1", ids::compact(rig.globex.id)), &[]),
        ] {
            let list = key.get(&format!("{USERS}?{query}")).await.is_ok();
            assert_eq!(texts_of(items_of(&list.json), "userName"), names, "{query}");
        }

        key.get(&format!("{USERS}?tenantId=x")).await.is_invalid(&["tenantId"]);
    }

    async fn an_external_id_belongs_to_one_user_of_a_tenant(store) {
        let (rig, key) = platform(store).await;
        let anna = key.post(USERS, rig.member("anna", "u-1")).await.is_created();
        key.post(USERS, rig.member("ben", "u-1")).await.is_taken("external_id_exists", &anna.id());
        let ben = key.post(USERS, rig.member("ben", "u-2")).await.is_created();
        let path = format!("{USERS}/{}", ben.id());
        key.patch(&path, json!({ "externalId": "u-1" })).await.is_taken("external_id_exists", &anna.id());
        assert_eq!(key.patch(&path, json!({ "externalId": null })).await.is_ok()["externalId"], Value::Null);
        let mut elsewhere = rig.member("carl", "u-1");
        elsewhere["tenantId"] = json!(ids::compact(rig.globex.id));
        let carl = key.post(USERS, elsewhere).await.is_created();
        let moved = json!({ "tenantId": ids::compact(rig.acme.id) });
        let carl = format!("{USERS}/{}", carl.id());
        key.patch(&carl, moved).await.is_taken("external_id_exists", &anna.id());
    }

    async fn a_login_at_a_provider_belongs_to_one_user(store) {
        let (rig, key) = platform(store).await;
        let (anna, ben) = (
            key.post(USERS, rig.member("anna", "u-1")).await.is_created().id(),
            key.post(USERS, rig.member("ben", "u-2")).await.is_created().id(),
        );
        for _ in 0..2 {
            let linked = key.put(&login_path(&anna, "platform"), json!({ "subject": "sub-1" })).await.is_ok();
            assert_eq!(linked.json, json!({ "provider": "platform", "subject": "sub-1" }));
        }

        let taken = key.put(&login_path(&ben, "platform"), json!({ "subject": "sub-1" })).await;
        let taken = taken.is_problem(ErrorCode::Conflict);
        assert_eq!((taken.string("reason"), &taken["id"]), ("external_login_exists", &Value::Null));
        key.put(&login_path(&ben, "other"), json!({ "subject": "sub-1" })).await.is_ok();
        key.put(&login_path(&anna, "platform"), json!({ "subject": "sub-9" })).await.is_ok();
        let shown = key.get(&format!("{USERS}/{anna}")).await.is_ok();
        assert_eq!(shown["externalLogins"], json!([{ "provider": "platform", "subject": "sub-9" }]));
        key.delete(&login_path(&anna, "platform")).await.has_no_content();
        key.delete(&login_path(&anna, "platform")).await.is_problem(ErrorCode::NotFound);
        assert_eq!(key.get(&format!("{USERS}/{anna}")).await.is_ok()["externalLogins"], json!([]));

        key.put(&login_path(&anna, "UPPER"), json!({ "subject": "" })).await.is_invalid(&["provider", "subject"]);
        key.put(&login_path(&anna, "p"), json!({ "subject": "x".repeat(256) })).await.is_invalid(&["subject"]);
        let nobody = ids::compact(ids::new_id());
        key.put(&login_path(&nobody, "p"), json!({ "subject": "x" })).await.is_problem(ErrorCode::NotFound);
    }
}
