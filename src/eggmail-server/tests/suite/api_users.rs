use eggmail_core::ids;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::security::auth_throttle::user_key;
use eggmail_server::security::dashboard_accounts::{LONGEST_PASSWORD, NewAccount, SHORTEST_PASSWORD};
use eggmail_server::security::passwords;
use eggmail_storage::records::{
    DashboardRole, DashboardUser, DashboardUserChange, DashboardUserUpdate, EndedSessions, Tenant,
};
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api_rig::{
    Answer, ApiRig, ApiServer, ApiSetup, Client, LOCKOUT, MAX_FAILED_SIGN_INS, items_of, one_with, texts_of,
};
use crate::api_sessions::enter;
use crate::stores::MINUTE;
use crate::user_rig::PASSWORD;

const USERS: &str = "/api/v1/admin/users";
const ME: &str = "/api/v1/me";
const OWN_PASSWORD: &str = "/api/v1/me/password";
const NEW_PASSWORD: &str = "a brand new password";
const ADMIN_PASSWORD: &str = "an admin password";
const TEMPORARY_PASSWORD: &str = "temporary password 1";
const THROTTLE_KEY: &[u8] = &[7; 32];

fn path_of(user: &DashboardUser) -> String {
    format!("{USERS}/{}", ids::compact(user.id))
}

fn reset_of(user: &DashboardUser) -> String {
    format!("{}/reset-password", path_of(user))
}

fn password_change(current: &str, new: &str) -> Value {
    json!({ "currentPassword": current, "newPassword": new })
}

fn id_of(tenant: &Tenant) -> String {
    ids::compact(tenant.id)
}

impl ApiRig {
    async fn path_of(&self, name: &str) -> String {
        path_of(&self.user(name).await)
    }

    async fn users(&self) -> Vec<DashboardUser> {
        self.config.dashboard_users().await.expect("the users are readable")
    }

    async fn enabled_administrators(&self) -> Vec<DashboardUser> {
        let users = self.users().await.into_iter();
        users.filter(|user| user.enabled && user.role == DashboardRole::Admin).collect()
    }

    async fn has_password(&self, name: &str, password: &str) -> bool {
        passwords::verify(password, &self.user(name).await.password_hash)
    }

    async fn sign_in(&self, name: &str, password: &str) -> Answer {
        self.anonymous().sign_in(name, password).await
    }

    async fn with_temporary_password(&self, name: &str) -> Client {
        let account = NewAccount {
            user_name: name,
            password: TEMPORARY_PASSWORD,
            role: DashboardRole::Admin,
            tenant_id: None,
            external_id: None,
            display_name: None,
            scopes: None,
            must_change_password: true,
        };
        account.create(&self.config, self.clock.as_ref()).await.expect("the account is created");
        enter(self.anonymous(), name, TEMPORARY_PASSWORD).await
    }
}

impl Client {
    async fn create_user(&self, body: Value) -> Answer {
        self.post(USERS, body).await
    }

    async fn create_administrator(&self, name: &str) -> String {
        let body = json!({ "userName": name, "role": "admin", "password": ADMIN_PASSWORD });
        self.create_user(body).await.is_created().id()
    }

    async fn set_enabled(&self, path: &str, is_enabled: bool) -> Answer {
        self.patch(path, json!({ "enabled": is_enabled })).await
    }

    async fn change_password(&self, current: &str, new: &str) -> Answer {
        self.post(OWN_PASSWORD, password_change(current, new)).await
    }

    async fn is_signed_out(&self) {
        self.get(ME).await.is_problem(ErrorCode::Unauthorized);
    }
}

on_both_stores! {
    async fn only_an_administrator_or_an_integration_makes_accounts(store) {
        let rig = ApiRig::new(store).await;
        rig.add_user("carol", DashboardRole::Member, Some(&rig.acme)).await;
        let known = rig.users().await.len();
        let body = json!({ "userName": "dave", "role": "member", "tenantId": id_of(&rig.acme) });
        rig.anonymous().create_user(body.clone()).await.is_problem(ErrorCode::Unauthorized);
        let others = [
            rig.signed_in("alice").await,
            rig.signed_in("carol").await,
            rig.key_of(&rig.acme).await,
            rig.token_of("bob").await,
            rig.admin_key_with(&["tenants"]).await,
        ];
        for client in others {
            client.create_user(body.clone()).await.is_problem(ErrorCode::Forbidden);
        }

        assert_eq!(rig.users().await.len(), known);
        rig.admin_key_with(&["users"]).await.create_user(body).await.is_created();
    }

    async fn a_new_user_gets_a_password_that_is_shown_once(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let body = json!({ "userName": "  Carol.Smith ", "role": "tenant", "tenantId": id_of(&rig.acme) });
        let created = admin.create_user(body).await.is_created();
        let path = format!("{USERS}/{}", created.id());
        let password = created.string("password");
        assert_eq!(created.header("Location"), Some(path.as_str()));
        assert!(password.len() >= SHORTEST_PASSWORD);
        let mut expected = json!({
            "id": created.id(),
            "userName": "carol.smith",
            "role": "tenant",
            "tenantId": id_of(&rig.acme),
            "enabled": true,
            "externalId": null,
            "createdAt": "2026-10-12T12:30:00.000Z",
            "password": password,
        });
        assert_eq!(created.json, expected);
        assert_eq!(rig.sign_in("Carol.Smith", password).await.is_ok()["role"], "tenant");

        expected.as_object_mut().expect("an object").remove("password");
        let mut shown = expected.clone();
        shown["externalLogins"] = json!([]);
        assert_eq!(admin.get(&path).await.is_ok().json, shown);
        let list = admin.get(USERS).await.is_ok();
        assert_eq!(texts_of(items_of(&list.json), "userName"), ["alice", "bob", "carol.smith", "root"]);
        assert_eq!(one_with(&list.json, "userName", "carol.smith"), &expected);
        let root = one_with(&list.json, "userName", "root");
        assert_eq!((&root["role"], &root["tenantId"]), (&json!("admin"), &Value::Null));
    }

    async fn a_chosen_password_is_never_echoed(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let body = json!({ "userName": "second.admin", "role": "admin", "password": ADMIN_PASSWORD });
        let created = admin.create_user(body).await.is_created();
        assert!(created["password"].is_null() && created["tenantId"].is_null());
        assert!(!created.text().contains(ADMIN_PASSWORD));
        assert_eq!(rig.user("second.admin").await.role, DashboardRole::Admin);
        assert!(rig.has_password("second.admin", ADMIN_PASSWORD).await);
        rig.sign_in("second.admin", ADMIN_PASSWORD).await.is_ok();
    }

    async fn an_invalid_new_user_names_the_field(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let unknown = ids::compact(ids::new_id());
        let too_long = "x".repeat(LONGEST_PASSWORD + 1);
        let refused = [
            (json!({ "userName": "", "role": "admin" }), "userName"),
            (json!({ "userName": "bad\u{7}name", "role": "admin" }), "userName"),
            (json!({ "userName": "x", "role": "superuser" }), "role"),
            (json!({ "userName": "x", "role": "member" }), "tenantId"),
            (json!({ "userName": "x", "role": "admin", "externalId": "7" }), "externalId"),
            (json!({ "userName": "x" }), "role"),
            (json!({ "userName": "x", "role": "admin", "password": "short" }), "password"),
            (json!({ "userName": "x", "role": "admin", "password": too_long }), "password"),
            (json!({ "userName": "x", "role": "tenant" }), "tenantId"),
            (json!({ "userName": "x", "role": "tenant", "tenantId": "not-an-id" }), "tenantId"),
            (json!({ "userName": "x", "role": "tenant", "tenantId": unknown }), "tenantId"),
            (json!({ "userName": "x", "role": "admin", "tenantId": id_of(&rig.acme) }), "tenantId"),
            (json!({ "userName": "alice", "role": "admin" }), "userName"),
            (json!({ "userName": "ALICE ", "role": "admin" }), "userName"),
            (json!({ "userName": "x", "role": "admin", "isAdmin": true }), "isAdmin"),
        ];
        for (body, field) in refused {
            admin.create_user(body).await.is_invalid(&[field]);
        }

        rig.suspend(&rig.acme).await;
        let late = json!({ "userName": "late", "role": "tenant", "tenantId": id_of(&rig.acme) });
        admin.create_user(late).await.is_invalid(&["tenantId"]);
        assert_eq!(rig.users().await.len(), 3);
    }

    async fn only_administrators_manage_users(store) {
        let rig = ApiRig::new(store).await;
        let bob = rig.user("bob").await;
        let calls = [
            (Method::GET, USERS.to_owned(), json!({})),
            (Method::POST, USERS.to_owned(), json!({ "userName": "evil", "role": "admin" })),
            (Method::GET, path_of(&bob), json!({})),
            (Method::PATCH, path_of(&bob), json!({ "enabled": false })),
            (Method::DELETE, path_of(&bob), json!({})),
            (Method::POST, reset_of(&bob), json!({})),
        ];
        let (alice, key) = (rig.signed_in("alice").await, rig.acme_key().await);
        for (method, path, body) in calls {
            let body = body.to_string();
            for client in [&alice, &key] {
                client.send_json(method.clone(), &path, &body).await.is_problem(ErrorCode::Forbidden);
            }

            let nobody = rig.anonymous().send_json(method, &path, &body).await;
            nobody.is_problem(ErrorCode::Unauthorized);
        }

        assert_eq!(rig.users().await.len(), 3);
        assert_eq!(rig.user("bob").await, bob);
    }

    async fn changes_to_users_need_the_token_of_the_session(store) {
        let rig = ApiRig::new(store).await;
        let (bob, root) = (rig.user("bob").await, rig.user("root").await);
        let admin = rig.signed_in("root").await.without_csrf_token();
        let body = json!({ "userName": "x1", "role": "admin" });
        admin.create_user(body).await.is_problem(ErrorCode::Forbidden);
        admin.set_enabled(&path_of(&bob), false).await.is_problem(ErrorCode::Forbidden);
        admin.delete(&path_of(&bob)).await.is_problem(ErrorCode::Forbidden);
        admin.post(&reset_of(&bob), json!({})).await.is_problem(ErrorCode::Forbidden);
        admin.change_password(PASSWORD, NEW_PASSWORD).await.is_problem(ErrorCode::Forbidden);
        assert_eq!((rig.user("bob").await, rig.user("root").await), (bob, root));
    }

    async fn an_unknown_user_is_not_found(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        for id in [ids::compact(ids::new_id()), "nope".to_owned()] {
            let path = format!("{USERS}/{id}");
            admin.get(&path).await.is_problem(ErrorCode::NotFound);
            admin.set_enabled(&path, false).await.is_problem(ErrorCode::NotFound);
            admin.delete(&path).await.is_problem(ErrorCode::NotFound);
            let reset = format!("{path}/reset-password");
            admin.post(&reset, json!({})).await.is_problem(ErrorCode::NotFound);
        }
    }

    async fn a_disabled_user_is_signed_out_until_enabled_again(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let (first, second) = (rig.signed_in("alice").await, rig.signed_in("alice").await);
        let path = rig.path_of("alice").await;
        assert_eq!(admin.set_enabled(&path, false).await.is_ok()["enabled"], false);
        first.is_signed_out().await;
        second.is_signed_out().await;
        rig.sign_in("alice", PASSWORD).await.is_problem(ErrorCode::Unauthorized);

        assert_eq!(admin.set_enabled(&path, true).await.is_ok()["enabled"], true);
        rig.sign_in("alice", PASSWORD).await.is_ok();
        first.is_signed_out().await;
    }

    async fn a_new_role_or_tenant_ends_the_sessions(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let path = rig.path_of("alice").await;
        let of_acme = rig.signed_in("alice").await;
        let moved = admin.patch(&path, json!({ "tenantId": id_of(&rig.globex) })).await.is_ok();
        assert_eq!(moved.string("tenantId"), id_of(&rig.globex));
        of_acme.is_signed_out().await;

        let of_globex = rig.signed_in("alice").await;
        let promoted = admin.patch(&path, json!({ "role": "admin" })).await.is_ok();
        assert_eq!((&promoted["role"], &promoted["tenantId"]), (&json!("admin"), &Value::Null));
        of_globex.is_signed_out().await;

        let as_admin = rig.signed_in("alice").await;
        as_admin.get(USERS).await.is_ok();
        let demotion = json!({ "role": "tenant", "tenantId": id_of(&rig.acme) });
        let demoted = admin.patch(&path, demotion).await.is_ok();
        assert_eq!((demoted.string("role"), demoted.string("tenantId")), ("tenant", id_of(&rig.acme).as_str()));
        as_admin.is_signed_out().await;
    }

    async fn an_invalid_change_names_the_field(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let bob = rig.user("bob").await;
        let refused = [
            (json!({}), "$"),
            (json!({ "role": "owner" }), "role"),
            (json!({ "tenantId": "zzz" }), "tenantId"),
            (json!({ "role": "admin", "tenantId": id_of(&rig.acme) }), "tenantId"),
            (json!({ "password": "x" }), "password"),
        ];
        for (body, field) in refused {
            admin.patch(&path_of(&bob), body).await.is_invalid(&[field]);
        }

        assert_eq!(rig.user("bob").await, bob);
        let other = admin.create_administrator("admin2").await;
        let without_tenant = admin.patch(&format!("{USERS}/{other}"), json!({ "role": "tenant" })).await;
        without_tenant.is_invalid(&["tenantId"]);
    }

    async fn a_password_reset_ends_the_sessions(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let alice = rig.signed_in("alice").await;
        let user = rig.user("alice").await;
        let reset = admin.post(&reset_of(&user), json!({})).await.is_ok();
        let generated = reset.string("password");
        assert!(generated.len() >= SHORTEST_PASSWORD);
        alice.is_signed_out().await;
        rig.sign_in("alice", PASSWORD).await.is_problem(ErrorCode::Unauthorized);
        rig.sign_in("alice", generated).await.is_ok();
        assert!(admin.get(&path_of(&user)).await.is_ok()["password"].is_null());

        let chosen = admin.post(&reset_of(&user), json!({ "password": NEW_PASSWORD })).await.is_ok();
        assert!(chosen["password"].is_null() && !chosen.text().contains(NEW_PASSWORD));
        rig.sign_in("alice", NEW_PASSWORD).await.is_ok();
        admin.post(&reset_of(&user), json!({ "password": "short" })).await.is_invalid(&["password"]);
    }

    async fn administrators_change_their_own_password_and_do_not_reset_it(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let own_reset = reset_of(&rig.user("root").await);
        admin.post(&own_reset, json!({})).await.is_problem(ErrorCode::Conflict);
        admin.get(ME).await.is_ok();
        assert!(rig.has_password("root", PASSWORD).await);
    }

    async fn a_temporary_password_only_opens_the_password_change(store) {
        let rig = ApiRig::new(store).await;
        let first = rig.with_temporary_password("firstadmin").await;
        assert_eq!(first.get(ME).await.is_ok()["mustChangePassword"], true);
        first.get(USERS).await.is_problem(ErrorCode::PasswordChangeRequired);
        first.get("/api/v1/admin/tenants").await.is_problem(ErrorCode::PasswordChangeRequired);
        let sneaky = first.create_user(json!({ "userName": "sneaky", "role": "admin" })).await;
        sneaky.is_problem(ErrorCode::PasswordChangeRequired);
        assert_eq!(rig.users().await.len(), 4);

        first.change_password(TEMPORARY_PASSWORD, NEW_PASSWORD).await.has_no_content();
        assert_eq!(first.get(ME).await.is_ok()["mustChangePassword"], false);
        first.get(USERS).await.is_ok();
        assert!(!passwords::requires_change(&rig.user("firstadmin").await.password_hash));
    }

    async fn a_temporary_password_stays_temporary_and_allows_signing_out(store) {
        let rig = ApiRig::new(store).await;
        let first = rig.with_temporary_password("firstadmin").await;
        assert!(passwords::requires_change(&rig.user("firstadmin").await.password_hash));
        assert!(rig.has_password("firstadmin", TEMPORARY_PASSWORD).await);
        first.delete("/api/v1/session").await.has_no_content();
        first.is_signed_out().await;

        let other = rig.signed_in("root").await;
        other.get(USERS).await.is_ok();
        assert_eq!(other.get(ME).await.is_ok()["mustChangePassword"], false);
    }

    async fn a_temporary_password_has_no_side_doors(store) {
        let rig = ApiRig::new(store).await;
        let first = rig.with_temporary_password("firstadmin").await;
        for path in ["/api/v1/ADMIN/users", "/api/v1/admin/users/", "/api/v1//admin/users", OWN_PASSWORD] {
            let answer = first.get(path).await;
            assert!(answer.status.is_client_error(), "{path}: {answer:?}");
        }

        let without_token = first.clone().without_csrf_token();
        let refused = without_token.change_password(TEMPORARY_PASSWORD, NEW_PASSWORD).await;
        refused.is_problem(ErrorCode::Forbidden);
        let for_acme = first.acting_for(rig.acme.id);
        let key = json!({ "name": "sneaky", "scopes": ["send"] });
        for_acme.post("/api/v1/api-keys", key).await.is_problem(ErrorCode::PasswordChangeRequired);
        let credential = json!({ "username": "sneaky@example.test" });
        let refused = for_acme.post("/api/v1/smtp-credentials", credential).await;
        refused.is_problem(ErrorCode::PasswordChangeRequired);
        assert!(rig.config.api_keys(rig.acme.id).await.expect("the keys are readable").is_empty());
    }

    async fn a_changed_password_ends_the_other_sessions(store) {
        let rig = ApiRig::new(store).await;
        let (this, other) = (rig.signed_in("alice").await, rig.signed_in("alice").await);
        this.change_password(PASSWORD, NEW_PASSWORD).await.has_no_content();
        this.get(ME).await.is_ok();
        other.is_signed_out().await;
        rig.sign_in("alice", PASSWORD).await.is_problem(ErrorCode::Unauthorized);
        rig.sign_in("alice", NEW_PASSWORD).await.is_ok();
    }

    async fn wrong_current_passwords_count_towards_the_lockout(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        for _ in 0..MAX_FAILED_SIGN_INS {
            let wrong = alice.change_password("not the password", NEW_PASSWORD).await;
            wrong.is_invalid(&["currentPassword"]);
        }

        let locked = alice.change_password(PASSWORD, NEW_PASSWORD).await.is_problem(ErrorCode::RateLimited);
        assert!(locked.header("Retry-After").is_some());
        rig.sign_in("alice", PASSWORD).await.is_problem(ErrorCode::RateLimited);
        assert!(rig.has_password("alice", PASSWORD).await);
        rig.pass(LOCKOUT + MINUTE);
        alice.change_password(PASSWORD, NEW_PASSWORD).await.has_no_content();
    }

    async fn a_new_password_is_checked_and_differs(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        alice.change_password(PASSWORD, "short").await.is_invalid(&["newPassword"]);
        alice.change_password(PASSWORD, PASSWORD).await.is_invalid(&["newPassword"]);
        let without_current = alice.post(OWN_PASSWORD, json!({ "newPassword": NEW_PASSWORD })).await;
        without_current.is_invalid(&["currentPassword"]);
        assert!(rig.has_password("alice", PASSWORD).await);

        let by_key = rig.acme_key().await.change_password(PASSWORD, NEW_PASSWORD).await;
        by_key.is_problem(ErrorCode::Forbidden);
        let by_nobody = rig.anonymous().change_password(PASSWORD, NEW_PASSWORD).await;
        by_nobody.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_deleted_user_is_signed_out_and_frees_the_name(store) {
        let rig = ApiRig::new(store).await;
        let (admin, alice) = (rig.signed_in("root").await, rig.signed_in("alice").await);
        let path = rig.path_of("alice").await;
        admin.delete(&path).await.has_no_content();
        alice.is_signed_out().await;
        admin.get(&path).await.is_problem(ErrorCode::NotFound);
        admin.delete(&path).await.is_problem(ErrorCode::NotFound);
        let again = json!({ "userName": "alice", "role": "tenant", "tenantId": id_of(&rig.acme) });
        admin.create_user(again).await.is_created();
    }

    async fn the_last_administrator_stays(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let root = rig.user("root").await;
        let disabled = admin.set_enabled(&path_of(&root), false).await.is_problem(ErrorCode::Conflict);
        assert_eq!(disabled["reason"], "last_admin");
        let demotion = json!({ "role": "tenant", "tenantId": id_of(&rig.acme) });
        admin.patch(&path_of(&root), demotion).await.is_problem(ErrorCode::Conflict);
        admin.delete(&path_of(&root)).await.is_problem(ErrorCode::Conflict);
        assert_eq!(rig.user("root").await, root);
        admin.get(ME).await.is_ok();
        admin.set_enabled(&path_of(&root), true).await.is_ok();
    }

    async fn an_administrator_can_leave_when_another_one_stays(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let second = format!("{USERS}/{}", admin.create_administrator("admin2").await);
        let root = rig.path_of("root").await;
        admin.set_enabled(&root, false).await.is_ok();
        admin.is_signed_out().await;

        let admin2 = enter(rig.anonymous(), "admin2", ADMIN_PASSWORD).await;
        admin2.set_enabled(&second, false).await.is_problem(ErrorCode::Conflict);
        admin2.delete(&second).await.is_problem(ErrorCode::Conflict);
        admin2.set_enabled(&root, true).await.is_ok();
        let demotion = json!({ "role": "tenant", "tenantId": id_of(&rig.acme) });
        assert_eq!(admin2.patch(&second, demotion).await.is_ok()["role"], "tenant");
        admin2.is_signed_out().await;
        let restored = rig.signed_in("root").await.patch(&second, json!({ "role": "admin" })).await.is_ok();
        assert_eq!(restored["role"], "admin");
        enter(rig.anonymous(), "admin2", ADMIN_PASSWORD).await.delete(&second).await.has_no_content();
    }

    async fn two_administrators_cannot_remove_each_other_at_once(store) {
        let rig = ApiRig::new(store).await;
        rig.add_user("root2", DashboardRole::Admin, None).await;
        let (first, second) = (rig.path_of("root").await, rig.path_of("root2").await);
        for round in 0..6 {
            let (one, other) = (rig.signed_in("root").await, rig.signed_in("root2").await);
            let is_deletion = round == 5;
            let answers = if is_deletion {
                tokio::join!(one.delete(&second), other.delete(&first))
            } else {
                tokio::join!(one.set_enabled(&second, false), other.set_enabled(&first, false))
            };
            let statuses = [answers.0.status, answers.1.status];
            let losses = [StatusCode::CONFLICT, StatusCode::UNAUTHORIZED];
            assert_eq!(statuses.iter().filter(|status| status.is_success()).count(), 1, "{statuses:?}");
            assert_eq!(statuses.iter().filter(|status| losses.contains(status)).count(), 1, "{statuses:?}");
            assert_eq!(rig.enabled_administrators().await.len(), 1);
            for user in rig.users().await {
                let enabled = DashboardUser { enabled: true, ..user };
                rig.config.upsert_dashboard_user(&enabled).await.expect("the user is saved");
            }
        }
    }

    async fn a_password_change_at_the_same_time_does_not_undo_a_disable(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let path = rig.path_of("alice").await;
        let mut current = PASSWORD.to_owned();
        for round in 0..3 {
            admin.set_enabled(&path, true).await.is_ok();
            let alice = rig.signed_in("alice").await;
            let next = format!("{NEW_PASSWORD} {round}");
            tokio::join!(admin.set_enabled(&path, false), alice.change_password(&current, &next));
            assert!(!rig.user("alice").await.enabled);
            if rig.has_password("alice", &next).await {
                current = next;
            }
        }
    }

    async fn a_password_change_never_overwrites_a_reset(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let user = rig.user("alice").await;
        let by_the_admin = "reset by the admin";
        let reset = DashboardUserChange {
            password_hash: Some(passwords::hash(by_the_admin)),
            ..DashboardUserChange::default()
        };
        let (change, applied) = tokio::join!(
            alice.change_password(PASSWORD, NEW_PASSWORD),
            rig.config.update_dashboard_user(user.id, &reset, &EndedSessions::All)
        );
        assert!(matches!(applied, Ok(DashboardUserUpdate::Applied(_))));
        assert!(rig.has_password("alice", by_the_admin).await, "the change answered {change:?}");
    }

    async fn changes_are_logged_without_passwords(store) {
        let rig = ApiRig::new(store).await;
        let admin = rig.signed_in("root").await;
        let body = json!({ "userName": "logged", "role": "tenant", "tenantId": id_of(&rig.acme) });
        let created = admin.create_user(body).await.is_created();
        let (user, id) = (rig.user("logged").await, created.id());
        admin.post(&reset_of(&user), json!({ "password": ADMIN_PASSWORD })).await.is_ok();
        let hash = rig.user("logged").await.password_hash;
        admin.set_enabled(&path_of(&user), false).await.is_ok();
        admin.delete(&path_of(&user)).await.has_no_content();
        rig.signed_in("alice").await.change_password(PASSWORD, NEW_PASSWORD).await.has_no_content();

        let (alice, tenant) = (ids::compact(rig.user("alice").await.id), id_of(&rig.acme));
        let about = format!("actor root, user {id} (logged)");
        let expected = [
            format!("created: {about}, role=tenant"),
            format!("password reset: {about}, password supplied"),
            format!("updated: {about}, enabled=false role=tenant tenant={tenant}"),
            format!("deleted: {about}"),
            format!("password changed: actor alice, user {alice} (alice), other sessions ended"),
        ];
        let lines = rig.logged();
        let about_users = lines.iter().filter(|line| line.contains("Dashboard user "));
        let expected = expected.map(|line| format!("Information api: Dashboard user {line}"));
        assert_eq!(about_users.collect::<Vec<_>>(), expected.iter().collect::<Vec<_>>());
        let everything = lines.join("\n");
        for secret in [created.string("password"), ADMIN_PASSWORD, NEW_PASSWORD, PASSWORD, "pbkdf2", &hash] {
            assert!(!everything.contains(secret));
        }
    }
}

on_postgres_store! {
    async fn servers_share_the_lockout_of_a_password_change(store) {
        let sharing = || ApiSetup { shared_throttle_key: Some(THROTTLE_KEY), ..ApiSetup::default() };
        let rig = ApiRig::with(store, sharing()).await;
        let other = ApiServer::start(&rig, sharing());
        let alice = rig.signed_in("alice").await;
        for _ in 0..MAX_FAILED_SIGN_INS {
            let wrong = alice.change_password("not the password", NEW_PASSWORD).await;
            wrong.is_invalid(&["currentPassword"]);
        }

        other.anonymous().sign_in("alice", PASSWORD).await.is_problem(ErrorCode::RateLimited);
        let secret = alice.cookie().trim_start_matches("eggmail_session=");
        let there = other.anonymous().with_session(secret, alice.csrf_token());
        there.change_password(PASSWORD, NEW_PASSWORD).await.is_problem(ErrorCode::RateLimited);
        let is_locked = async |name: &str| other.api.throttle.check(&[&user_key(name)]).await.retry_after.is_some();
        assert!(is_locked("alice").await);
        assert!(!is_locked("bob").await);
    }
}
