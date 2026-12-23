use std::sync::Arc;

use eggmail_server::maintenance::Maintenance;
use eggmail_server::submission::Submission;
use eggmail_storage::records::IdempotencyKey;

use crate::action_rig::eventually;
use crate::intake_rig::{accepted, submission, submitter};
use crate::runtime_rig::{RECIPIENT, message_about};
use crate::stores::{DAY, TestStore};

const EXPIRED_KEYS: &str = "Information maintenance: idempotency.expired: 1 rows in ";

fn maintenance_of(store: &TestStore) -> Arc<Maintenance> {
    Arc::new(Maintenance::new(Arc::clone(&store.storage), store.clock.clone(), store.log.clone()))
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
