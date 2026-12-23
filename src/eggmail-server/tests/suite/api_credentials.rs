use eggmail_server::api::authentication::Scope;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::security::api_keys::{self, KeyKind};
use eggmail_server::security::passwords;
use eggmail_storage::records::{ApiKey, SmtpCredential};
use serde_json::{Value, json};

use crate::api_rig::{Answer, ApiRig, Client, items_of, one_with, texts_of, with_settings};

const KEYS: &str = "/api/v1/api-keys";
const CREDENTIALS: &str = "/api/v1/smtp-credentials";

impl ApiRig {
    async fn stored_key(&self, token: &str) -> Option<ApiKey> {
        self.config.find_api_key(&api_keys::digest_of(token)).await.expect("the keys are readable")
    }

    async fn stored_credential(&self, user_name: &str) -> Option<SmtpCredential> {
        self.config.find_smtp_credential(user_name).await.expect("the credentials are readable")
    }
}

impl Client {
    async fn create_key(&self, name: &str, scopes: Value) -> Answer {
        self.post(KEYS, json!({ "name": name, "scopes": scopes })).await
    }

    async fn create_credential(&self, user_name: &str) -> Answer {
        self.post(CREDENTIALS, json!({ "username": user_name })).await
    }
}

on_both_stores! {
    async fn a_new_key_is_shown_once_and_works_at_once(store) {
        let rig = ApiRig::new(store).await;
        let creator = rig.acme_key().await;
        let created = creator.create_key(" Reporting ", json!(["suppressions", "read"])).await.is_created();
        let (id, token) = (created.id(), created.string("key"));
        assert_eq!(KeyKind::of_token(token), Some(KeyKind::Tenant));
        assert_eq!(created.header("Location"), Some(format!("{KEYS}/{id}").as_str()));
        let mut expected = json!({
            "id": id,
            "name": "Reporting",
            "prefix": &token[..12],
            "scopes": ["read", "suppressions"],
            "createdAt": "2026-10-12T12:30:00.000Z",
            "lastUsedAt": null,
            "key": token,
        });
        assert_eq!(created.json, expected);

        let stored = rig.stored_key(token).await.expect("the key is stored by its digest");
        assert_eq!((stored.tenant_id, stored.scopes.as_str()), (rig.acme.id, "read,suppressions"));
        expected.as_object_mut().expect("an object").remove("key");
        let list = creator.get(KEYS).await.is_ok();
        assert_eq!(one_with(&list.json, "id", &id), &expected);
        assert!(!list.text().contains(token));
        assert_eq!(rig.anonymous().with_key(token).get("/api/v1/me").await.is_ok()["user"], "Reporting");
    }

    async fn a_revoked_key_stops_working_and_is_no_longer_listed(store) {
        let rig = ApiRig::new(store).await;
        let (key, other_key) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        let created = key.create_key("Temporary", json!(["read"])).await.is_created();
        let path = format!("{KEYS}/{}", created.id());
        let temporary = rig.anonymous().with_key(created.string("key"));
        other_key.delete(&path).await.is_problem(ErrorCode::NotFound);
        assert!(!other_key.get(KEYS).await.is_ok().text().contains(&created.id()));
        temporary.get("/api/v1/messages").await.is_ok();

        key.delete(&path).await.has_no_content();
        key.delete(&path).await.is_problem(ErrorCode::NotFound);
        key.delete(&format!("{KEYS}/not-an-id")).await.is_problem(ErrorCode::NotFound);
        assert!(!key.get(KEYS).await.is_ok().text().contains(&created.id()));
        temporary.get("/api/v1/messages").await.is_problem(ErrorCode::Unauthorized);
    }

    async fn a_key_needs_a_name_and_known_scopes(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        key.create_key("", json!([])).await.is_invalid(&["name", "scopes"]);
        key.create_key("x", json!(["root"])).await.is_invalid(&["scopes"]);
        key.create_key(&"n".repeat(81), json!(["read"])).await.is_invalid(&["name"]);
        key.create_key(&"n".repeat(80), json!(["read"])).await.is_created();
    }

    async fn a_key_grants_only_scopes_it_has(store) {
        let rig = ApiRig::new(store).await;
        let limited = rig.key_with(&rig.acme, &[Scope::Keys, Scope::Read]).await;
        limited.create_key("escalate", json!(["read", "send"])).await.is_invalid(&["scopes"]);
        limited.create_key("allowed", json!(["read"])).await.is_created();
        limited.create_credential("mailer").await.is_problem(ErrorCode::Forbidden);
        assert_eq!(rig.stored_credential("mailer").await, None);

        let every_scope: Vec<_> = Scope::ALL.into_iter().map(Scope::name).collect();
        rig.signed_in("alice").await.create_key("all", json!(every_scope)).await.is_created();
        let without_keys = rig.key_with(&rig.acme, &[Scope::Read, Scope::Send, Scope::Domains]).await;
        without_keys.get(KEYS).await.is_problem(ErrorCode::Forbidden);
        without_keys.get(CREDENTIALS).await.is_problem(ErrorCode::Forbidden);
        without_keys.create_credential("mailer").await.is_problem(ErrorCode::Forbidden);
    }

    async fn the_number_of_credentials_is_limited(store) {
        let limits = [("Api:MaxApiKeysPerTenant", "2"), ("Api:MaxSmtpCredentialsPerTenant", "1")];
        let rig = ApiRig::with(store, with_settings(&limits)).await;
        let key = rig.acme_key().await;
        let second = key.create_key("two", json!(["read"])).await.is_created();
        key.create_key("three", json!(["read"])).await.is_invalid(&["name"]);
        key.delete(&format!("{KEYS}/{}", second.id())).await.has_no_content();
        key.create_key("three", json!(["read"])).await.is_created();
        key.create_credential("first").await.is_created();
        key.create_credential("second").await.is_invalid(&["username"]);
    }

    async fn an_smtp_credential_gets_a_password_that_is_stored_as_a_hash(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        let created = key.create_credential(" app-mailer ").await.is_created();
        let password = created.string("password");
        assert!(password.len() >= 24);
        let mut expected = json!({
            "id": created.id(),
            "username": "app-mailer",
            "createdAt": "2026-10-12T12:30:00.000Z",
            "enabled": true,
            "password": password,
        });
        assert_eq!(created.json, expected);
        let stored = rig.stored_credential("app-mailer").await.expect("the credential is stored");
        assert_eq!((stored.tenant_id, stored.enabled), (rig.acme.id, true));
        assert!(!stored.password_hash.contains(password));
        assert!(passwords::verify(password, &stored.password_hash));
        assert!(!passwords::verify(&format!("{password}x"), &stored.password_hash));

        expected.as_object_mut().expect("an object").remove("password");
        assert_eq!(key.get(CREDENTIALS).await.is_ok().json, json!([expected]));
    }

    async fn an_smtp_user_name_is_plain_text(store) {
        let rig = ApiRig::new(store).await;
        let key = rig.acme_key().await;
        for name in ["", "ab", "has space", "semi;colon", &"n".repeat(65)] {
            key.create_credential(name).await.is_invalid(&["username"]);
        }

        for name in ["abc", "app.mailer_1@example.com", &"n".repeat(64)] {
            key.create_credential(name).await.is_created();
        }
    }

    async fn smtp_user_names_are_unique_on_the_server(store) {
        let rig = ApiRig::new(store).await;
        let (key, other_key) = (rig.acme_key().await, rig.key_of(&rig.globex).await);
        let mine = key.create_credential("shared-name").await.is_created();
        other_key.create_credential("shared-name").await.is_invalid(&["username"]);
        key.create_credential("shared-name").await.is_invalid(&["username"]);

        let path = format!("{CREDENTIALS}/{}", mine.id());
        other_key.delete(&path).await.is_problem(ErrorCode::NotFound);
        assert!(items_of(&other_key.get(CREDENTIALS).await.is_ok().json).is_empty());
        let list = key.get(CREDENTIALS).await.is_ok();
        assert_eq!(texts_of(items_of(&list.json), "username"), ["shared-name"]);
        key.delete(&path).await.has_no_content();
        key.delete(&path).await.is_problem(ErrorCode::NotFound);
        other_key.create_credential("shared-name").await.is_created();
    }
}
