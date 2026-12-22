use eggmail_storage::records::{MessageQuery, StatCounter, StatKey};

use crate::harness::{DAY, START, TENANT_A};

on_every_store! {
    async fn maintenance_runs_repeatedly_on_an_empty_store(store) {
        let first = store.maintenance.run(store.now()).await.expect("maintenance runs");
        let second = store.maintenance.run(store.now()).await.expect("maintenance runs again");
        assert!(!first.is_empty());
        let jobs = |reports: &[eggmail_storage::records::MaintenanceReport]| -> Vec<&str> {
            reports.iter().map(|report| report.job).collect()
        };
        assert_eq!(jobs(&first), jobs(&second));
    }

    async fn maintenance_never_removes_waiting_mail(store) {
        let message = store.accept(store.message()).await;
        store.clock.advance(100 * DAY);
        for _ in 0..2 {
            store.maintenance.run(store.now()).await.expect("maintenance runs");
        }

        assert!(store.raw_of(message.message_id).await.is_some());
        let expired = store.queue.claim_expired("reaper", 10, store.now()).await.expect("the queue is readable");
        assert_eq!(expired.len(), 1);
    }

    async fn health_names_the_settings_without_a_retention_limit(store) {
        let health = store.maintenance.health().await.expect("the health is known");
        assert!(health.is_ready);
        assert!(!health.warnings.iter().any(|warning| warning.starts_with("retention_unlimited")));

        let store = store
            .reopen_with(|options| {
                options.retention.metadata_days = 0;
                options.retention.stats_daily_days = 0;
            })
            .await;
        let health = store.maintenance.health().await.expect("the health is known");
        let unlimited: Vec<&String> =
            health.warnings.iter().filter(|warning| warning.starts_with("retention_unlimited")).collect();
        assert_eq!(
            unlimited,
            ["retention_unlimited:Retention:MetadataDays", "retention_unlimited:Stats:DailyRetentionDays"]
        );
    }

    async fn closing_twice_is_harmless(store) {
        let key = StatKey {
            hour_start: START,
            tenant_id: TENANT_A,
            sending_domain: "s.example".to_owned(),
            recipient_domain: "a.example".to_owned(),
        };
        store.statistics.add(key, StatCounter::Accepted, 3);
        store.close().await;
        store.close().await;
    }
}

on_full_stores! {
    async fn maintenance_removes_expired_history_and_reports_the_rows(store) {
        store.accept(store.message()).await;
        store.clock.advance(40 * DAY);
        let reports = store.maintenance.run(store.now()).await.expect("maintenance runs");
        assert!(reports.iter().any(|report| report.job.starts_with("retention") && report.rows > 0), "{reports:?}");
        let page = store.history.search(&MessageQuery::default()).await.expect("the history is readable");
        assert!(page.items.is_empty());
    }
}
