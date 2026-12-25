use std::time::Duration;

use bytes::Bytes;
use eggmail_core::{ids, timestamps};
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::security::api_keys::{self, KeyKind};
use eggmail_storage::records::{AgentConnection, AgentRecipientRule, AgentSendMode, DashboardRole, UserAccessToken};
use http::{Method, StatusCode};
use serde_json::json;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::api_rig::{ApiRig, Client, with_settings};
use crate::stores::{MINUTE, SECOND, TestStore};

const MAILBOXES_OF_A_PERSON: &str = "/api/v1/mail/mailboxes";
const SHOP: &str = "https://shop.example.com";

fn tokens_of(user_id: Uuid) -> String {
    format!("/api/v1/admin/users/{}/access-tokens", ids::compact(user_id))
}

fn agent_of(user_id: Uuid, created_at: OffsetDateTime) -> AgentConnection {
    AgentConnection {
        id: ids::new_id(),
        user_id,
        name: "Assistant".to_owned(),
        mailbox_ids: Vec::new(),
        can_draft: false,
        can_organize: false,
        send_mode: AgentSendMode::Never,
        recipient_rule: AgentRecipientRule::Anyone,
        recipients: Vec::new(),
        daily_send_limit: 0,
        client_id: None,
        key_hash: None,
        refresh_token_hash: None,
        previous_refresh_token_hash: None,
        refresh_token_rotated_at: None,
        refresh_secret: None,
        send_day: 0,
        send_count: 0,
        created_at,
        last_used_at: None,
        revoked_at: None,
    }
}

impl ApiRig {
    pub(crate) async fn token_of(&self, name: &str) -> Client {
        let path = tokens_of(self.user(name).await.id);
        let created = self.signed_in("root").await.post_nothing(&path).await.is_created();
        self.anonymous().with_key(created.string("token"))
    }

    async fn is_refused(&self, token: &Client) {
        token.get(MAILBOXES_OF_A_PERSON).await.is_problem(ErrorCode::Unauthorized);
    }
}

impl TestStore {
    async fn add_token(&self, change: impl FnOnce(&mut UserAccessToken)) -> String {
        let generated = api_keys::generate(KeyKind::Person);
        let mut token = UserAccessToken {
            token_hash: generated.digest,
            user_id: self.user("alice").await.id,
            agent_connection_id: None,
            audience: None,
            created_at: self.now(),
            expires_at: self.now() + MINUTE,
        };
        change(&mut token);
        self.config.add_access_token(&token).await.expect("the token is saved");
        generated.token
    }
}

on_both_stores! {
    async fn a_platform_gets_a_token_that_opens_the_mail_of_one_person(store) {
        let rig = ApiRig::new(store).await;
        let path = tokens_of(rig.user("alice").await.id);
        let platform = rig.admin_key_with(&["users"]).await;
        for (body, lifetime) in [
            (json!({}), Duration::from_mins(15)),
            (json!({ "expiresInSeconds": 60 }), MINUTE),
            (json!({ "expiresInSeconds": 3600 }), Duration::from_hours(1)),
        ] {
            let created = platform.post(&path, body).await.is_created();
            let expires_at = timestamps::iso_milliseconds(rig.now() + lifetime);
            assert_eq!(created.string("expiresAt"), expires_at);
            let token = rig.anonymous().with_key(created.string("token"));
            assert!(token.get(MAILBOXES_OF_A_PERSON).await.is_ok().items().is_empty());
            let shown = rig.logged().iter().any(|line| line.contains(created.string("token")));
            assert!(!shown, "a token never reaches the log");
        }

        let line = "Information api: Dashboard user access token created: actor admin key platform, user ";
        assert_eq!(rig.logged().iter().filter(|logged| logged.starts_with(line)).count(), 3);
    }

    async fn a_page_of_the_platform_uses_a_token_but_never_the_session(store) {
        let rig = ApiRig::with(store, with_settings(&[("Api:EmbedOrigins", SHOP)])).await;
        rig.add_user("lan", DashboardRole::Member, Some(&rig.acme)).await;
        let token = rig.token_of("lan").await.with("Origin", SHOP);
        let seen = token.get(MAILBOXES_OF_A_PERSON).await.is_ok();
        assert_eq!(seen.header("Access-Control-Allow-Origin"), Some(SHOP));
        assert_eq!((seen.header("Vary"), seen.header("Access-Control-Allow-Credentials")), (Some("Origin"), None));

        let session = rig.signed_in("lan").await;
        session.get(MAILBOXES_OF_A_PERSON).await.is_ok();
        session.with("Origin", SHOP).get(MAILBOXES_OF_A_PERSON).await.is_problem(ErrorCode::Unauthorized);

        let asks = |origin: &str| rig.anonymous().with("Origin", origin).with("Access-Control-Request-Method", "POST");
        let question = asks(SHOP).send(Method::OPTIONS, MAILBOXES_OF_A_PERSON, None, Bytes::new()).await;
        let allowed = question.has_status(StatusCode::NO_CONTENT);
        assert!(allowed.header("Access-Control-Allow-Headers").is_some_and(|names| names.contains("authorization")));
        for (origin, path) in [("https://elsewhere.example", MAILBOXES_OF_A_PERSON), (SHOP, "/api/v1/admin/tenants")] {
            let answer = asks(origin).send(Method::OPTIONS, path, None, Bytes::new()).await;
            assert_eq!(answer.header("Access-Control-Allow-Origin"), None, "{origin} {path}");
        }
    }

    async fn a_token_ends_with_its_time(store) {
        let rig = ApiRig::new(store).await;
        let token = rig.token_of("alice").await;
        rig.clock.advance(15 * MINUTE - SECOND);
        token.get(MAILBOXES_OF_A_PERSON).await.is_ok();
        rig.clock.advance(SECOND);
        rig.is_refused(&token).await;
    }

    async fn all_tokens_of_a_person_can_be_revoked(store) {
        let rig = ApiRig::new(store).await;
        let (first, second, of_bob) =
            (rig.token_of("alice").await, rig.token_of("alice").await, rig.token_of("bob").await);
        let path = tokens_of(rig.user("alice").await.id);
        rig.admin_key_with(&["users"]).await.delete(&path).await.has_no_content();
        rig.is_refused(&first).await;
        rig.is_refused(&second).await;
        of_bob.get(MAILBOXES_OF_A_PERSON).await.is_ok();
    }

    async fn a_token_follows_the_state_of_its_person(store) {
        let rig = ApiRig::new(store).await;
        let (alice, bob) = (rig.token_of("alice").await, rig.token_of("bob").await);
        let root = rig.signed_in("root").await;
        let path = format!("/api/v1/admin/users/{}", ids::compact(rig.user("alice").await.id));
        root.patch(&path, json!({ "enabled": false })).await.is_ok();
        rig.is_refused(&alice).await;
        rig.suspend(&rig.globex).await;
        bob.get(MAILBOXES_OF_A_PERSON).await.is_problem(ErrorCode::TenantDisabled);
    }

    async fn there_is_no_token_for_somebody_without_mail(store) {
        let rig = ApiRig::new(store).await;
        let root = rig.signed_in("root").await;
        let disabled = rig.add_user("carol", DashboardRole::Member, Some(&rig.acme)).await;
        let path = format!("/api/v1/admin/users/{}", ids::compact(disabled.id));
        root.patch(&path, json!({ "enabled": false })).await.is_ok();
        rig.suspend(&rig.globex).await;
        for (name, reason) in [("root", "user_is_admin"), ("carol", "user_disabled"), ("bob", "tenant_disabled")] {
            let refused = root.post_nothing(&tokens_of(rig.user(name).await.id)).await;
            assert_eq!(refused.is_problem(ErrorCode::Conflict).string("reason"), reason, "{name}");
        }

        let path = tokens_of(rig.user("alice").await.id);
        for seconds in [0, 59, 3601] {
            let body = json!({ "expiresInSeconds": seconds });
            root.post(&path, body).await.is_invalid(&["expiresInSeconds"]);
        }

        let platform = rig.admin_key_with(&["users"]).await;
        platform.post_nothing(&tokens_of(rig.user("root").await.id)).await.is_problem(ErrorCode::NotFound);
        root.post_nothing(&tokens_of(ids::new_id())).await.is_problem(ErrorCode::NotFound);
    }

    async fn a_token_made_for_an_agent_or_another_service_does_not_open_the_mail(store) {
        let rig = ApiRig::new(store).await;
        let agent = agent_of(rig.user("alice").await.id, rig.now());
        rig.config.upsert_agent_connection(&agent).await.expect("the connection is saved");
        let of_agent = rig.add_token(|token| token.agent_connection_id = Some(agent.id)).await;
        let of_service = rig.add_token(|token| token.audience = Some("https://other.example".to_owned())).await;
        for token in [of_agent, of_service] {
            rig.is_refused(&rig.anonymous().with_key(&token)).await;
        }
    }
}
