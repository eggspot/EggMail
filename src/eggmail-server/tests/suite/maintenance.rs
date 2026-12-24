use std::sync::Arc;

use eggmail_core::ids;
use eggmail_server::maintenance::Maintenance;
use eggmail_server::security::api_keys::{self, KeyKind};
use eggmail_server::submission::Submission;
use eggmail_storage::records::{
    AgentConnection, AgentRecipientRule, AgentSendMode, DashboardRole, IdempotencyKey, OAuthClient, UserAccessToken,
};
use uuid::Uuid;

use crate::action_rig::eventually;
use crate::intake_rig::{accepted, submission, submitter};
use crate::runtime_rig::{RECIPIENT, message_about};
use crate::stores::{DAY, HOUR, START, TestStore};

const EXPIRED_KEYS: &str = "Information maintenance: idempotency.expired: 1 rows in ";

fn maintenance_of(store: &TestStore) -> Arc<Maintenance> {
    Arc::new(Maintenance::new(Arc::clone(&store.storage), store.clock.clone(), store.log.clone()))
}

fn a_connection(user_id: Uuid) -> AgentConnection {
    AgentConnection {
        id: ids::new_id(),
        user_id,
        name: "Assistant".to_owned(),
        mailbox_ids: Vec::new(),
        can_draft: false,
        can_organize: false,
        send_mode: AgentSendMode::Never,
        recipient_rule: AgentRecipientRule::KnownContacts,
        recipients: Vec::new(),
        daily_send_limit: 20,
        client_id: None,
        key_hash: None,
        refresh_token_hash: None,
        previous_refresh_token_hash: None,
        refresh_token_rotated_at: None,
        refresh_secret: None,
        send_day: 0,
        send_count: 0,
        created_at: START,
        last_used_at: None,
        revoked_at: None,
    }
}

on_both_stores! {
    async fn expired_data_is_removed_as_soon_as_the_server_runs_and_the_log_says_so(store) {
        let acme = store.add_sending_tenant("Acme", "example.org").await;
        let submission = Submission {
            message_id: None,
            idempotency: Some(IdempotencyKey { key: "order-7".to_owned(), fingerprint: None, lifetime: None }),
            ..submission(&acme, message_about("once", &[RECIPIENT]), &[RECIPIENT])
        };
        accepted(submitter(&store).submit(submission).await);
        store.pass(2 * DAY);

        let maintenance = maintenance_of(&store);
        let running = tokio::spawn(async move { maintenance.run().await });
        let says_so = async || store.logged().iter().any(|line| line.starts_with(EXPIRED_KEYS));
        eventually("the expired key is removed", says_so).await;
        running.abort();
    }

    async fn what_ai_connections_leave_behind_is_removed(store) {
        let tenant = store.add_tenant("Acme", START, true).await;
        let user = store.add_user("anna", DashboardRole::Member, Some(&tenant)).await;
        let config = store.config.clone();
        for (client_id, age) in [("egmc_unused", 2 * DAY), ("egmc_used", 2 * DAY), ("egmc_new", HOUR)] {
            let client = OAuthClient {
                client_id: client_id.to_owned(),
                name: "Assistant".to_owned(),
                redirect_uris: vec!["https://app.example/callback".to_owned()],
                created_at: store.now() - age,
            };
            config.upsert_oauth_client(&client).await.expect("the application is saved");
        }

        let mut ids = Vec::new();
        for (age, is_usable, revoked_for) in [
            (DAY, true, None),
            (100 * DAY, true, Some(80 * DAY)),
            (100 * DAY, true, Some(91 * DAY)),
            (HOUR, false, None),
            (2 * DAY, false, None),
        ] {
            let now = store.now();
            let connection = AgentConnection {
                client_id: Some("egmc_used".to_owned()),
                key_hash: is_usable.then(|| api_keys::generate(KeyKind::Agent).digest),
                created_at: now - age,
                revoked_at: revoked_for.map(|time| now - time),
                ..a_connection(user.id)
            };
            config.upsert_agent_connection(&connection).await.expect("the connection is saved");
            ids.push(connection.id);
        }

        let mut tokens = Vec::new();
        for is_expired in [true, false] {
            let digest = api_keys::generate(KeyKind::AgentAccess).digest;
            let token = UserAccessToken {
                token_hash: digest.clone(),
                user_id: user.id,
                agent_connection_id: Some(ids[0]),
                audience: None,
                created_at: store.now() - DAY,
                expires_at: if is_expired { store.now() - HOUR } else { store.now() + HOUR },
            };
            config.add_access_token(&token).await.expect("the token is saved");
            tokens.push(digest);
        }

        let maintenance = maintenance_of(&store);
        assert!(maintenance.start());
        eventually("the run ends", async || !maintenance.state().is_running).await;
        assert_eq!(maintenance.state().problem, None);
        let mut kept = Vec::new();
        for id in ids {
            kept.push(config.agent_connection(id).await.expect("the connections are readable").is_some());
        }

        assert_eq!(kept, [true, true, false, true, false]);
        for (client_id, is_kept) in [("egmc_unused", false), ("egmc_used", true), ("egmc_new", true)] {
            let client = config.oauth_client(client_id).await.expect("the applications are readable");
            assert_eq!(client.is_some(), is_kept, "{client_id}");
        }

        for (digest, is_kept) in tokens.iter().zip([false, true]) {
            let token = config.find_access_token(digest).await.expect("the tokens are readable");
            assert_eq!(token.is_some(), is_kept);
        }
    }

    async fn a_run_that_fails_is_logged_and_shown_until_the_next_one(store) {
        let maintenance = maintenance_of(&store);
        store.storage.close().await;
        assert!(maintenance.start());
        eventually("the run ends", async || !maintenance.state().is_running).await;
        let state = maintenance.state();
        assert_eq!(state.problem, Some("The maintenance run failed; see the server log."));
        assert!(state.finished_at.is_some() && state.reports.is_empty());
        let logged = store.logged();
        let is_logged = |line: &String| line.starts_with("Error maintenance: maintenance run failed");
        assert!(logged.iter().any(is_logged), "{logged:?}");
    }
}
