use std::collections::HashSet;
use std::time::Duration;

use eggmail_core::ids;
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::security::api_keys;
use eggmail_server::security::auth_throttle::user_key;
use eggmail_server::security::dashboard_accounts::set_password;
use eggmail_server::security::passwords::{self, hashing_places};
use eggmail_storage::records::{DashboardUser, DashboardUserUpdate, Tenant};
use http::{Method, StatusCode};
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, LOCKOUT, MAX_FAILED_SIGN_INS, with_settings};
use crate::stores::{DAY, HOUR, MINUTE, together};
use crate::user_rig::PASSWORD;

const SESSION: &str = "/api/v1/session";
const ME: &str = "/api/v1/me";
const DOMAINS: &str = "/api/v1/domains";

fn cookie_of(answer: &Answer) -> &str {
    answer.header("Set-Cookie").expect("a session cookie")
}

fn secret_of(answer: &Answer) -> &str {
    let value = cookie_of(answer).strip_prefix("eggmail_session=").expect("the cookie of a session");
    value.split(';').next().unwrap_or_default()
}

pub(crate) async fn enter(client: Client, name: &str, password: &str) -> Client {
    let answer = client.sign_in(name, password).await.is_ok();
    let client = client.with_session(secret_of(&answer), "");
    let csrf_token = client.get(ME).await.is_ok().string("csrfToken").to_owned();
    let secret = secret_of(&answer).to_owned();
    client.with_session(&secret, &csrf_token)
}

fn a_new_domain(name: &str) -> Value {
    json!({ "name": name })
}

on_both_stores! {
    async fn a_call_without_credentials_gets_a_bearer_challenge(store) {
        let rig = ApiRig::new(store).await;
        let answer = rig.anonymous().get(DOMAINS).await.is_problem(ErrorCode::Unauthorized);
        assert_eq!(answer.header("WWW-Authenticate"), Some("Bearer"));
        for authorization in [
            "Basic dXNlcjpwYXNz",
            "Bearer",
            "Bearer not-a-key",
            "Bearer egm_AAAAAAAA_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
        ] {
            let answer = rig.anonymous().with("Authorization", authorization).get(DOMAINS).await;
            answer.is_problem(ErrorCode::Unauthorized);
        }
    }

    async fn the_last_use_of_a_key_is_noted_at_most_once_a_minute(store) {
        let rig = ApiRig::new(store).await;
        let token = rig.add_key(&rig.acme, &[Scope::Domains]).await;
        let client = rig.anonymous().with_key(&token);
        let last_used = async || {
            let key = rig.config.find_api_key(&api_keys::digest_of(&token)).await.expect("the keys are readable");
            key.expect("the key exists").last_used_at
        };
        let first = rig.now();
        client.get(DOMAINS).await.is_ok();
        assert_eq!(last_used().await, Some(first));
        rig.clock.advance(Duration::from_secs(10));
        client.get(DOMAINS).await.is_ok();
        assert_eq!(last_used().await, Some(first));
        rig.clock.advance(2 * MINUTE);
        client.get(DOMAINS).await.is_ok();
        assert_eq!(last_used().await, Some(rig.now()));
    }

    async fn a_revoked_key_stops_working(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.key_with(&rig.acme, &[Scope::Domains, Scope::Keys]).await;
        let keys = key.get("/api/v1/api-keys").await.is_ok();
        let id = keys.json[0]["id"].as_str().expect("an id");
        key.delete(&format!("/api/v1/api-keys/{id}")).await.has_no_content();
        key.get(DOMAINS).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_key_works_only_within_its_scopes(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.key_with(&rig.acme, &[Scope::Read]).await;
        let message = json!({ "from": "a@example.com", "to": ["b@x.test"], "subject": "s", "text": "t" });
        let refused = key.post("/api/v1/messages", message).await.is_problem(ErrorCode::Forbidden);
        assert!(refused.string("detail").contains("'send'"), "{refused:?}");
        key.get("/api/v1/webhooks").await.is_problem(ErrorCode::Forbidden);
        key.get("/api/v1/messages").await.is_ok();
    }

    async fn a_key_reaches_neither_the_administration_nor_another_tenant(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        key.get("/api/v1/admin/tenants").await.is_problem(ErrorCode::Forbidden);
        key.get("/api/v1/admin/status").await.is_problem(ErrorCode::Forbidden);
        key.clone().acting_for(rig.globex.id).get(DOMAINS).await.is_problem(ErrorCode::Forbidden);
        key.clone().with("X-Tenant-Id", "not-an-id").get(DOMAINS).await.is_problem(ErrorCode::Forbidden);
        key.acting_for(rig.acme.id).get(DOMAINS).await.is_ok();
    }

    async fn a_suspended_tenant_loses_its_keys_and_sessions(store) {
        let rig = ApiRig::new(store).await;
        let (key, session) = (rig.acme_key().await, rig.signed_in("alice").await);
        rig.suspend(&rig.acme).await;
        key.get(DOMAINS).await.is_problem(ErrorCode::TenantDisabled);
        session.get(DOMAINS).await.is_problem(ErrorCode::TenantDisabled);
        rig.anonymous().sign_in("alice", PASSWORD).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn signing_in_answers_who_it_is_and_sets_a_hardened_cookie(store) {
        let rig = ApiRig::new(store).await;
        let answer = rig.anonymous().sign_in("alice", PASSWORD).await.is_ok();
        assert_eq!(answer.json, json!({ "user": "alice", "role": "tenant", "tenantId": ids::compact(rig.acme.id) }));
        let secret = secret_of(&answer);
        assert!(secret.len() >= 43, "{} characters", secret.len());
        let attributes = cookie_of(&answer).split_once(';').expect("the cookie has attributes").1;
        assert_eq!(attributes, " Path=/; HttpOnly; SameSite=Strict");
        let stored = async |id: &[u8]| rig.config.find_dashboard_session(id).await.expect("the sessions are readable");
        assert!(stored(&api_keys::digest_of(secret)).await.is_some());
        assert!(stored(secret.as_bytes()).await.is_none());
    }

    async fn every_session_has_its_own_random_secret_and_token(store) {
        let rig = ApiRig::new(store).await;
        let (mut secrets, mut tokens) = (HashSet::new(), HashSet::new());
        for _ in 0..10 {
            let alice = enter(rig.anonymous(), "alice", PASSWORD).await;
            let secret = alice.cookie().strip_prefix("eggmail_session=").expect("the cookie of a session");
            let token = alice.csrf_token();
            assert!(token.len() >= 22 && token != secret, "{token}");
            assert!(tokens.insert(token.to_owned()) && secrets.insert(secret.to_owned()), "a value came back");
        }

        for body in [json!({ "user": "alice", "password": "wrong" }).to_string(), "{".to_owned()] {
            let refused = rig.anonymous().send_json(Method::POST, SESSION, &body).await;
            assert_eq!(refused.header("Set-Cookie"), None, "{refused:?}");
        }
    }

    async fn a_session_planted_by_somebody_else_is_never_adopted(store) {
        let rig = ApiRig::new(store).await;
        let planted = "A".repeat(43);
        let victim = rig.anonymous().with_session(&planted, "").sign_in("alice", PASSWORD).await.is_ok();
        assert_ne!(secret_of(&victim), planted);
        rig.anonymous().with_session(&planted, "").get(ME).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn credentials_count_only_where_they_belong(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let secret = alice.cookie().strip_prefix("eggmail_session=").expect("the cookie of a session");
        let key = rig.add_key(&rig.acme, &Scope::ALL).await;
        for query in [
            format!("eggmail_session={secret}"),
            format!("session={secret}"),
            format!("access_token={key}"),
            format!("api_key={key}"),
            format!("key={key}"),
            format!("token={key}"),
            format!("Authorization=Bearer%20{key}"),
        ] {
            rig.anonymous().get(&format!("{ME}?{query}")).await.is_problem(ErrorCode::Unauthorized);
        }

        let bearer = format!("Bearer {key}");
        for (name, value) in [
            ("X-Api-Key", key.as_str()),
            ("X-Auth-Token", &key),
            ("Api-Key", &key),
            ("X-Session", secret),
            ("X-Authorization", &bearer),
            ("Proxy-Authorization", &bearer),
            ("Cookie", &format!("eggmail_session={key}")),
            ("Authorization", &format!("Bearer {secret}")),
            ("Authorization", &format!("Bearer {}", key.to_lowercase())),
            ("Authorization", &format!("{bearer}x")),
        ] {
            rig.anonymous().with(name, value).get(DOMAINS).await.is_problem(ErrorCode::Unauthorized);
        }

        for scheme in ["bearer ", "BEARER ", "Bearer  "] {
            rig.anonymous().with("Authorization", &format!("{scheme}{key}")).get(DOMAINS).await.is_ok();
        }
    }

    async fn a_form_of_another_site_cannot_sign_in(store) {
        let rig = ApiRig::new(store).await;
        let body = json!({ "user": "alice", "password": PASSWORD }).to_string();
        for content_type in ["application/x-www-form-urlencoded", "text/plain", "multipart/form-data; boundary=x"] {
            let stranger = rig.anonymous().with("Origin", "https://evil.example");
            let answer = stranger.send(Method::POST, SESSION, Some(content_type), body.clone().into()).await;
            let answer = answer.has_status(StatusCode::UNSUPPORTED_MEDIA_TYPE);
            assert_eq!(answer.header("Set-Cookie"), None);
            assert_eq!(answer.header("Access-Control-Allow-Origin"), None);
        }
    }

    async fn the_cookie_is_secure_except_without_encryption_on_this_machine(store) {
        let rig = ApiRig::new(store).await;
        let local = rig.anonymous();
        let remote = rig.anonymous().at_address("203.0.113.7");
        let cases =
            [(local.clone(), false), (local.over_https(), true), (remote.clone(), true), (remote.over_https(), true)];
        for (client, is_secure) in cases {
            let answer = client.sign_in("alice", PASSWORD).await.is_ok();
            assert_eq!(cookie_of(&answer).contains("; Secure"), is_secure, "{answer:?}");
        }
    }

    async fn the_security_of_the_cookie_can_be_chosen(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:CookieSecure", "Always")])).await;
        let answer = rig.anonymous().sign_in("alice", PASSWORD).await.is_ok();
        assert!(cookie_of(&answer).contains("; Secure"), "{answer:?}");

        let never = crate::api_rig::ApiServer::start(&rig, with_settings(&[("Api:CookieSecure", "Never")]));
        let answer = never.anonymous().at_address("203.0.113.7").sign_in("alice", PASSWORD).await.is_ok();
        assert!(!cookie_of(&answer).contains("; Secure"), "{answer:?}");
    }

    async fn a_wrong_password_looks_like_an_unknown_user(store) {
        let rig = ApiRig::new(store).await;
        let wrong = rig.anonymous().sign_in("alice", "nope").await.is_problem(ErrorCode::Unauthorized);
        let unknown = rig.anonymous().sign_in("mallory", "nope").await.is_problem(ErrorCode::Unauthorized);
        assert_eq!(wrong["detail"], unknown["detail"]);
        assert_eq!(wrong.header("Set-Cookie"), None);
        rig.anonymous().sign_in("", "").await.is_invalid(&["user", "password"]);
        rig.anonymous().post(SESSION, json!({})).await.is_invalid(&["user", "password"]);
        rig.anonymous().sign_in(&"a".repeat(257), &"p".repeat(1025)).await.is_invalid(&["user", "password"]);
    }

    async fn failed_sign_ins_lock_the_address_and_the_user_for_a_while(store) {
        let rig = ApiRig::new(store).await;
        let client = rig.anonymous().at_address("198.51.100.9");
        for _ in 0..MAX_FAILED_SIGN_INS {
            client.sign_in("alice", "bad").await.is_problem(ErrorCode::Unauthorized);
        }

        let locked = client.sign_in("alice", PASSWORD).await.is_problem(ErrorCode::RateLimited);
        let wait: u64 = locked.header("Retry-After").and_then(|wait| wait.parse().ok()).expect("a waiting time");
        assert!((1..=LOCKOUT.as_secs()).contains(&wait), "{wait}");
        rig.clock.advance(LOCKOUT + MINUTE);
        client.sign_in("alice", PASSWORD).await.is_ok();
    }

    async fn guesses_sent_all_at_once_are_locked_out_too(store) {
        let rig = ApiRig::new(store).await;
        let client = rig.anonymous().at_address("198.51.100.9");
        let answers = together((0..60).map(|_| client.sign_in("alice", "bad"))).await;
        let checked = answers.iter().filter(|answer| answer.status == StatusCode::UNAUTHORIZED).count();
        let locked = answers.iter().filter(|answer| answer.status == StatusCode::TOO_MANY_REQUESTS).count();
        assert_eq!(checked + locked, answers.len());
        assert!((MAX_FAILED_SIGN_INS..MAX_FAILED_SIGN_INS + hashing_places()).contains(&checked), "{checked}");
    }

    async fn failures_of_the_smtp_listener_lock_the_dashboard_too(store) {
        let rig = ApiRig::new(store).await;
        for _ in 0..MAX_FAILED_SIGN_INS {
            rig.server.api.throttle.record_failure(&["198.51.100.77", &user_key("bob")]).await;
        }

        let same_address = rig.anonymous().at_address("198.51.100.77");
        same_address.sign_in("alice", PASSWORD).await.is_problem(ErrorCode::RateLimited);
        let other_address = rig.anonymous().at_address("198.51.100.78");
        other_address.sign_in("bob", PASSWORD).await.is_problem(ErrorCode::RateLimited);
        other_address.sign_in("alice", PASSWORD).await.is_ok();
    }

    async fn a_padded_user_name_shares_the_count_of_the_user(store) {
        let rig = ApiRig::new(store).await;
        let names = ["alice", "alice ", " alice", "ALICE", " Alice  "];
        let addresses = ["198.51.100.10", "198.51.100.11", "198.51.100.12", "198.51.100.13", "198.51.100.14"];
        for (name, address) in names.into_iter().zip(addresses) {
            rig.anonymous().at_address(address).sign_in(name, "bad").await.is_problem(ErrorCode::Unauthorized);
        }

        let elsewhere = rig.anonymous().at_address("198.51.100.99");
        elsewhere.sign_in("alice\t", PASSWORD).await.is_problem(ErrorCode::RateLimited);
    }

    async fn a_success_clears_the_count_of_the_user_but_not_of_the_address(store) {
        let rig = ApiRig::new(store).await;
        let client = rig.anonymous().at_address("203.0.113.5");
        for _ in 1..MAX_FAILED_SIGN_INS {
            client.sign_in("alice", "guess").await.is_problem(ErrorCode::Unauthorized);
        }

        client.sign_in("alice", PASSWORD).await.is_ok();
        client.sign_in("bob", PASSWORD).await.is_ok();
        for address in ["198.51.100.30", "198.51.100.31", "198.51.100.32", "198.51.100.33"] {
            rig.anonymous().at_address(address).sign_in("alice", "bad").await.is_problem(ErrorCode::Unauthorized);
        }

        rig.anonymous().at_address("198.51.100.40").sign_in("alice", PASSWORD).await.is_ok();
        client.sign_in("carol", "guess").await.is_problem(ErrorCode::Unauthorized);
        client.sign_in("bob", PASSWORD).await.is_problem(ErrorCode::RateLimited);
    }

    async fn me_describes_the_caller(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let expected = json!({
            "user": "alice",
            "userId": ids::compact(rig.user("alice").await.id),
            "role": "tenant",
            "tenantId": ids::compact(rig.acme.id),
            "tenantName": "Acme Corp",
            "csrfToken": alice.csrf_token(),
            "authenticatedBy": "session",
            "scopes": null,
            "mustChangePassword": false,
            "mustSetUpSecondFactor": false,
            "hasPassword": true,
            "isCompanyAdmin": true,
        });
        assert_eq!(alice.get(ME).await.is_ok().json, expected);

        let root = rig.signed_in("root").await.get(ME).await.is_ok();
        assert_eq!((&root["role"], &root["tenantId"]), (&json!("admin"), &Value::Null));
        let key = rig.key_with(&rig.acme, &[Scope::Send, Scope::Read]).await.get(ME).await.is_ok();
        assert_eq!(key["authenticatedBy"], "api_key");
        assert_eq!(key["scopes"], json!(["read", "send"]));
        assert_eq!(key["csrfToken"], Value::Null);
    }

    async fn a_change_in_a_session_needs_its_token(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let without = alice.clone().without_csrf_token();
        without.post(DOMAINS, a_new_domain("example.net")).await.is_problem(ErrorCode::Forbidden);
        let wrong = without.clone().with("X-CSRF-Token", "wrong-token");
        wrong.post(DOMAINS, a_new_domain("example.net")).await.is_problem(ErrorCode::Forbidden);
        without.get(DOMAINS).await.is_ok();
        alice.post(DOMAINS, a_new_domain("example.net")).await.is_created();

        let key = rig.key_with(&rig.acme, &[Scope::Domains]).await;
        key.post(DOMAINS, a_new_domain("example.org")).await.is_created();
    }

    async fn signing_out_ends_the_session_for_good(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        alice.clone().without_csrf_token().delete(SESSION).await.is_problem(ErrorCode::Forbidden);
        alice.get(ME).await.is_ok();
        let answer = alice.delete(SESSION).await.has_no_content();
        for attribute in ["Path=/", "HttpOnly", "SameSite=Strict", "Max-Age=0"] {
            assert!(cookie_of(&answer).contains(&format!("; {attribute}")), "{attribute}: {answer:?}");
        }

        assert_eq!(secret_of(&answer), "");
        alice.get(ME).await.is_problem(ErrorCode::Unauthorized);
        alice.delete(SESSION).await.has_no_content();
        rig.anonymous().delete(SESSION).await.has_no_content();
    }

    async fn a_user_of_a_suspended_tenant_can_still_sign_out(store) {
        let rig = ApiRig::new(store).await;
        let (alice, again) = (rig.signed_in("alice").await, rig.signed_in("alice").await);
        rig.suspend(&rig.acme).await;
        again.without_csrf_token().delete(SESSION).await.is_problem(ErrorCode::Forbidden);
        alice.delete(SESSION).await.has_no_content();
        rig.config.upsert_tenant(&Tenant { enabled: true, ..rig.acme.clone() }).await.expect("the tenant is saved");
        alice.get(ME).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_new_sign_in_replaces_the_session_of_the_browser(store) {
        let rig = ApiRig::new(store).await;
        let first = enter(rig.anonymous(), "alice", PASSWORD).await;
        let second = enter(first.clone(), "alice", PASSWORD).await;
        assert_ne!(first.cookie(), second.cookie());
        first.get(ME).await.is_problem(ErrorCode::Unauthorized);
        second.get(ME).await.is_ok();
    }

    async fn sessions_end_after_their_lifetime_and_when_idle(store) {
        let rig = ApiRig::new(store).await;
        let active = enter(rig.anonymous(), "alice", PASSWORD).await;
        for _ in 0..6 {
            rig.clock.advance(114 * MINUTE);
            active.get(ME).await.is_ok();
        }

        rig.clock.advance(114 * MINUTE);
        active.get(ME).await.is_problem(ErrorCode::Unauthorized);

        let idle = enter(rig.anonymous(), "bob", PASSWORD).await;
        rig.clock.advance(2 * HOUR + 30 * MINUTE);
        idle.get(ME).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_person_who_wants_to_stay_is_signed_in_for_a_month(store) {
        let rig = ApiRig::new(store).await;
        let staying = |name: &str| json!({ "user": name, "password": PASSWORD, "remember": true });
        let answer = rig.anonymous().post(SESSION, staying("alice")).await.is_ok();
        let attributes = cookie_of(&answer).split_once(';').expect("the cookie has attributes").1;
        assert_eq!(attributes, " Path=/; HttpOnly; SameSite=Strict; Max-Age=2592000");
        let alice = rig.anonymous().with_session(secret_of(&answer), "");
        rig.clock.advance(29 * DAY);
        alice.get(ME).await.is_ok();
        rig.clock.advance(DAY + MINUTE);
        alice.get(ME).await.is_problem(ErrorCode::Unauthorized);

        let answer = rig.anonymous().post(SESSION, staying("root")).await.is_ok();
        assert!(!cookie_of(&answer).contains("Max-Age"), "{answer:?}");
        let root = rig.anonymous().with_session(secret_of(&answer), "");
        rig.clock.advance(3 * HOUR);
        root.get(ME).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_disabled_user_loses_the_session(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        let disabled = DashboardUser { enabled: false, ..rig.user("alice").await };
        rig.config.upsert_dashboard_user(&disabled).await.expect("the user is saved");
        alice.get(ME).await.is_problem(ErrorCode::Unauthorized);
        rig.anonymous().sign_in("alice", PASSWORD).await.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_new_password_ends_every_session_of_the_user(store) {
        let rig = ApiRig::new(store).await;
        let (first, second) = (rig.signed_in("alice").await, rig.signed_in("alice").await);
        let alice = rig.user("alice").await;
        let update = set_password(&rig.config, alice.id, "a brand new password").await.expect("the password is set");
        assert!(matches!(update, DashboardUserUpdate::Applied(_)), "{update:?}");
        first.get(ME).await.is_problem(ErrorCode::Unauthorized);
        second.get(ME).await.is_problem(ErrorCode::Unauthorized);
        rig.anonymous().sign_in("alice", PASSWORD).await.is_problem(ErrorCode::Unauthorized);
        rig.anonymous().sign_in("alice", "a brand new password").await.is_ok();
        let nobody = set_password(&rig.config, ids::new_id(), "a brand new password").await.expect("an answer");
        assert!(matches!(nobody, DashboardUserUpdate::NotFound), "{nobody:?}");
    }

    async fn a_weak_password_hash_is_renewed_at_the_next_sign_in(store) {
        let rig = ApiRig::new(store).await;
        assert!(passwords::needs_new_hash(&rig.user("bob").await.password_hash));
        rig.anonymous().sign_in("bob", PASSWORD).await.is_ok();
        let renewed = rig.user("bob").await.password_hash;
        assert!(!passwords::needs_new_hash(&renewed));
        assert!(passwords::verify(PASSWORD, &renewed));
    }

    async fn the_administration_is_closed_to_tenant_users(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        for page in ["tenants", "status", "settings", "certificates", "storage/switch"] {
            alice.get(&format!("/api/v1/admin/{page}")).await.is_problem(ErrorCode::Forbidden);
        }

        alice.post_nothing("/api/v1/admin/maintenance/run").await.is_problem(ErrorCode::Forbidden);
    }

    async fn an_administrator_names_the_tenant_to_act_for(store) {
        let rig = ApiRig::new(store).await;
        let root = rig.signed_in("root").await;
        root.get(DOMAINS).await.is_invalid(&["X-Tenant-Id"]);
        root.clone().with("X-Tenant-Id", "acme").get(DOMAINS).await.is_invalid(&["X-Tenant-Id"]);
        root.clone().acting_for(ids::new_id()).get(DOMAINS).await.is_problem(ErrorCode::NotFound);
        for (tenant, domain) in [(&rig.acme, "example.com"), (&rig.globex, "globex.test")] {
            let domains = root.clone().acting_for(tenant.id).get(DOMAINS).await.is_ok();
            assert_eq!(domains.json[0]["name"], domain);
        }

        root.get("/api/v1/admin/tenants").await.is_ok();
    }

    async fn a_tenant_user_acts_only_for_their_own_tenant(store) {
        let rig = ApiRig::new(store).await;
        let alice = rig.signed_in("alice").await;
        alice.clone().acting_for(rig.globex.id).get(DOMAINS).await.is_problem(ErrorCode::Forbidden);
        alice.acting_for(rig.acme.id).get(DOMAINS).await.is_ok();
    }
}
