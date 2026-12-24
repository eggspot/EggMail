use std::time::Duration;

use eggmail_storage::options::{HistoryMode, StorageOptions};
use eggmail_storage::records::{
    AcceptedMessage, DeliveryAttempt, DeliveryOutcome, MessageQuery, StatCounter, SuppressionReason,
};
use eggmail_storage::{StorageError, StorageErrorKind, migration};
use eggmail_testkit::{PostgresDatabase, PostgresRole};

use crate::harness::{DAY, START, TENANT_A, TestStore, count, draft};
use crate::postgres_support::{partition, refusal, report_of, run, value, values};

const NOT_ALLOWED: &str = "42501";
const PRIVILEGES: [&str; 7] = ["SELECT", "INSERT", "UPDATE", "DELETE", "TRUNCATE", "REFERENCES", "TRIGGER"];
const READ_ONLY_WARNINGS: &str = "postgres_read_only";

struct RoleSplit {
    database: PostgresDatabase,
    owner: PostgresRole,
    runtime: PostgresRole,
    reader: PostgresRole,
}

impl RoleSplit {
    async fn create() -> Self {
        let database = PostgresDatabase::create().await.expect("a second database");
        let owner = database.add_role("owner").await;
        let runtime = database.add_role("runtime").await;
        let reader = database.add_role("reader").await;
        database.give_to(&owner).await;
        Self { database, owner, runtime, reader }
    }

    fn use_two_roles(&self, options: &mut StorageOptions) {
        options.postgres.owner_connection_string = Some(self.database.connection_string_of(&self.owner));
        options.postgres.runtime_connection_string = Some(self.database.connection_string_of(&self.runtime));
    }

    fn use_three_roles(&self, options: &mut StorageOptions) {
        self.use_two_roles(options);
        options.postgres.read_only_connection_string = Some(self.database.connection_string_of(&self.reader));
        options.postgres.read_only_max_pool_size = 3;
    }

    async fn migrate_by_hand(&self, reader: Option<&PostgresRole>) {
        let script = migration::script(Some(&self.runtime.name), reader.map(|role| role.name.as_str()));
        let owner = self.database.connect_as(&self.owner).await;
        run(&owner, &script.expect("a script")).await;
    }

    async fn close(self, store: TestStore) {
        store.close().await;
        self.database.remove().await;
    }
}

async fn refused_start(store: &TestStore, change: impl FnOnce(&mut StorageOptions)) -> StorageError {
    store.try_open_another(change).await.err().expect("the start is refused")
}

on_postgres_store! {
    async fn mail_flows_with_the_runtime_role_and_only_the_owner_changes_the_schema(store) {
        let split = RoleSplit::create().await;
        let store = store.reopen_with(|options| split.use_two_roles(options)).await;
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        let message = AcceptedMessage { retain_raw: true, ..store.message_to(&["a@example.org", "b@example.org"]) };
        let message = store.accept(message).await;
        for delivery in store.claim().await {
            let attempt = if delivery.recipient.local_part() == "a" {
                DeliveryAttempt {
                    webhook_events: vec![draft("message.delivered")],
                    ..store.attempt(&delivery, DeliveryOutcome::Delivered)
                }
            } else {
                DeliveryAttempt {
                    suppress: Some(SuppressionReason::HardBounce),
                    ..store.attempt(&delivery, DeliveryOutcome::Failed)
                }
            };
            store.record_attempt(attempt).await;
        }

        assert_eq!(store.status(message.message_id).await.as_deref(), Some("partial"));
        assert_eq!(store.retained(TENANT_A, message.message_id).await, Some(message.raw));
        assert!(store.config.is_suppressed(TENANT_A, "b@example.org").await.expect("readable"));
        assert_eq!(store.claim_webhooks().await.len(), 1);
        assert_eq!(count(&store.hourly(Some(TENANT_A)).await, StatCounter::Accepted), 2);

        store.clock.advance(4 * DAY);
        assert_eq!(report_of(&store.maintain().await, "partitions.create").rows, 15);
        let late = store.accept(store.message()).await;
        assert!(store.detail(late.message_id).await.is_some());
        let health = store.health().await;
        assert!(health.is_ready);
        assert_eq!(health.details["role_split"], "true");
        assert_eq!(health.details["runtime_role"], split.runtime.name);
        assert!(!health.warnings.iter().any(|warning| warning == "postgres_single_role"));
        split.close(store).await;
    }

    async fn one_role_for_everything_is_a_warning(store) {
        assert!(store.health().await.warnings.iter().any(|warning| warning == "postgres_single_role"));
        let warnings = store.log.messages(eggmail_core::LogLevel::Warning);
        assert!(warnings.iter().any(|warning| warning.contains("both owner and runtime role")), "{warnings:?}");
    }

    async fn the_runtime_role_has_the_rows_and_nothing_else(store) {
        let split = RoleSplit::create().await;
        let store = store.reopen_with(|options| split.use_two_roles(options)).await;
        let runtime = split.database.connect_as(&split.runtime).await;
        let day = partition("message_event", START);
        let owners = format!(
            "SELECT DISTINCT tableowner::text FROM pg_tables WHERE tablename IN ('delivery_queue', '{day}')"
        );
        assert_eq!(values::<String>(&runtime, &owners).await, [split.owner.name.as_str()]);
        for change in [
            "CREATE TABLE sneaky (a int)".to_owned(),
            "DROP TABLE delivery_queue".to_owned(),
            "TRUNCATE delivery_queue".to_owned(),
            "ALTER TABLE delivery_queue ADD COLUMN sneaky int".to_owned(),
            "CREATE INDEX sneaky ON delivery_queue (attempt)".to_owned(),
            "DROP TABLE eggmail_schema_version".to_owned(),
            "CREATE TABLE sneaky PARTITION OF message_event FOR VALUES FROM (1) TO (2)".to_owned(),
            format!("ALTER TABLE message_event DETACH PARTITION {day}"),
        ] {
            assert_eq!(refusal(&runtime, &change).await, NOT_ALLOWED, "{change}");
        }

        let tables = ["delivery_queue", "message_spool", "webhook_outbox", "tenant", "message_index", "recent_event"];
        for table in tables {
            for (number, privilege) in PRIVILEGES.iter().enumerate() {
                let sql = format!("SELECT has_table_privilege('{table}', '{privilege}')");
                assert_eq!(value::<bool>(&runtime, &sql).await, number < 4, "{privilege} on {table}");
            }
        }

        for sql in [
            "SELECT has_database_privilege(current_database(), 'CREATE')",
            "SELECT has_schema_privilege('public', 'CREATE')",
        ] {
            assert!(!value::<bool>(&runtime, sql).await, "{sql}");
        }

        split.close(store).await;
    }

    async fn a_database_nobody_migrated_is_refused_until_the_script_ran(store) {
        let split = RoleSplit::create().await;
        let runtime_only = |options: &mut StorageOptions| {
            options.postgres.owner_connection_string = None;
            options.postgres.runtime_connection_string = Some(split.database.connection_string_of(&split.runtime));
            options.postgres.auto_migrate = false;
            options.history.mode = HistoryMode::StatsOnly;
        };
        let refused = refused_start(&store, runtime_only).await;
        assert_eq!(refused.kind(), StorageErrorKind::Failed);
        assert!(refused.to_string().contains("schema is at version 0"), "{refused}");

        split.migrate_by_hand(None).await;
        split.migrate_by_hand(None).await;
        let store = store.reopen_with(runtime_only).await;
        store.accept(store.message()).await;
        store.claim_one().await;
        let health = store.health().await;
        assert!(health.is_ready);
        assert_eq!(health.details["schema_version"], health.details["schema_version_expected"]);
        split.close(store).await;
    }

    async fn history_and_statistics_are_read_with_the_read_only_role(store) {
        let split = RoleSplit::create().await;
        let store = store.reopen_with(|options| split.use_three_roles(options)).await;
        store.add_endpoint(TENANT_A, true, &["*"]).await;
        let message = store.accept(AcceptedMessage { retain_raw: true, ..store.message() }).await;
        let id = message.message_id;
        store.record(&store.claim_one().await, DeliveryOutcome::Delivered).await;

        assert_eq!(store.status(id).await.as_deref(), Some("delivered"));
        let query = MessageQuery { tenant_id: Some(TENANT_A), limit: 10, ..MessageQuery::default() };
        assert_eq!(store.history.search(&query).await.expect("the history is readable").items.len(), 1);
        assert_eq!(store.events(id).await.len(), 2);
        assert_eq!(store.retained(TENANT_A, id).await, Some(message.raw));
        let recipients = store.history.recipients(TENANT_A, &[id], 5).await.expect("the recipients are readable");
        assert_eq!(recipients[&id], ["alice@example.org"]);
        let today = eggmail_storage::instants::day_number(START);
        assert_eq!(store.history.stored_bytes(today).await.expect("the sizes are readable").len(), 1);
        assert_eq!(count(&store.hourly(Some(TENANT_A)).await, StatCounter::Delivered), 1);
        assert!(!store.recent_events(Some(TENANT_A), 10).await.is_empty());

        let client = split.database.connect().await;
        let sessions = format!(
            "SELECT count(*) FROM pg_stat_activity WHERE usename = '{}' AND application_name = 'eggmail-readonly'",
            split.reader.name
        );
        assert!(value::<i64>(&client, &sessions).await > 0);
        let health = store.health().await;
        assert!(health.is_ready);
        assert_eq!(health.details["read_only_role"], split.reader.name);
        assert!(!health.warnings.iter().any(|warning| warning.starts_with(READ_ONLY_WARNINGS)));

        store.clock.advance(4 * DAY);
        store.maintain().await;
        let late = store.accept(store.message()).await;
        assert!(store.detail(late.message_id).await.is_some());
        split.close(store).await;
    }

    async fn the_read_only_role_reads_history_and_statistics_and_nothing_else(store) {
        let split = RoleSplit::create().await;
        let store = store.reopen_with(|options| split.use_three_roles(options)).await;
        let reader = split.database.connect_as(&split.reader).await;
        for (number, privilege) in PRIVILEGES.iter().enumerate() {
            let sql = format!(
                "SELECT tablename::text FROM pg_tables WHERE schemaname = 'public' \
                 AND has_table_privilege(format('%I.%I', schemaname, tablename), '{privilege}')"
            );
            let mut found = values::<String>(&reader, &sql).await;
            let mut expected = if number == 0 { migration::READ_ONLY_TABLES.to_vec() } else { Vec::new() };
            found.sort();
            expected.sort_unstable();
            assert_eq!(found, expected, "{privilege}");
        }

        for sql in [
            "SELECT * FROM setting",
            "SELECT * FROM encryption_key",
            "BEGIN READ WRITE; DELETE FROM recent_event",
            "BEGIN READ WRITE; CREATE TABLE sneaky (a int)",
        ] {
            assert_eq!(refusal(&reader, sql).await, NOT_ALLOWED, "{sql}");
        }

        split.close(store).await;
    }

    async fn a_read_that_takes_too_long_is_a_timeout_and_not_an_outage(store) {
        let split = RoleSplit::create().await;
        let store = store
            .reopen_with(|options| {
                split.use_three_roles(options);
                options.postgres.read_only_statement_timeout = Duration::from_secs(1);
            })
            .await;
        let message = store.accept(store.message()).await;
        let blocker = split.database.connect().await;
        run(&blocker, "BEGIN; LOCK TABLE message_index IN ACCESS EXCLUSIVE MODE").await;
        let stopped = store.history.message(TENANT_A, message.message_id).await.expect_err("the read is stopped");
        assert_eq!(stopped.kind(), StorageErrorKind::QueryTimeout);
        assert!(stopped.to_string().contains("Postgres:ReadOnlyStatementTimeoutSeconds"), "{stopped}");

        let read = store.history.message(TENANT_A, message.message_id);
        assert!(tokio::time::timeout(Duration::from_millis(100), read).await.is_err());
        run(&blocker, "ROLLBACK").await;
        assert!(store.detail(message.message_id).await.is_some());
        split.close(store).await;
    }

    async fn a_read_only_role_that_cannot_log_in_is_only_a_warning(store) {
        let split = RoleSplit::create().await;
        let store = store.reopen_with(|options| split.use_three_roles(options)).await;
        let reader = &split.reader.name;
        split.database.run_on_server(&format!("ALTER ROLE {reader} NOLOGIN")).await;
        let end_sessions =
            format!("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE usename = '{reader}'");
        split.database.run_on_server(&end_sessions).await;
        let health = store.health().await;
        assert!(health.is_ready);
        assert!(health.warnings.iter().any(|warning| warning == "postgres_read_only_unavailable"));
        assert!(!health.warnings.iter().any(|warning| warning == "postgres_unavailable"));
        split.close(store).await;
    }

    async fn a_read_only_role_with_too_many_privileges_is_reported(store) {
        let split = RoleSplit::create().await;
        let store = store.reopen_with(|options| split.use_three_roles(options)).await;
        let owner = split.database.connect_as(&split.owner).await;
        let reader = &split.reader.name;
        for (change, is_reported) in [
            (format!("GRANT SELECT ON dkim_key TO {reader}"), true),
            (format!("REVOKE SELECT ON dkim_key FROM {reader}"), false),
            (format!("GRANT INSERT ON recent_event TO {reader}"), true),
        ] {
            run(&owner, &change).await;
            let health = store.health().await;
            assert!(health.is_ready, "{change}");
            let mut warnings = health.warnings.iter();
            let found = warnings.any(|warning| warning == "postgres_read_only_role_too_privileged");
            assert_eq!(found, is_reported, "{change}");
        }

        split.close(store).await;
    }

    async fn a_read_only_role_that_does_not_exist_is_named_with_the_way_out(store) {
        let split = RoleSplit::create().await;
        let missing = split.database.connection_string_with(&[("username", "nobody_made_this_role")]);
        let refused = refused_start(&store, |options| {
            split.use_two_roles(options);
            options.postgres.read_only_connection_string = Some(missing);
        })
        .await;
        let explanation = refused.to_string();
        for part in [
            "'nobody_made_this_role'",
            "does not exist",
            "CREATE ROLE nobody_made_this_role",
            "Postgres:ReadOnlyConnectionString",
        ] {
            assert!(explanation.contains(part), "{part}: {explanation}");
        }

        split.database.remove().await;
    }

    async fn a_read_only_role_without_its_grants_stops_the_start(store) {
        let split = RoleSplit::create().await;
        split.migrate_by_hand(None).await;
        let without_migration = |options: &mut StorageOptions| {
            split.use_three_roles(options);
            options.postgres.auto_migrate = false;
        };
        let explanation = refused_start(&store, without_migration).await.to_string();
        assert!(explanation.contains(&split.reader.name), "{explanation}");
        assert!(explanation.contains("Apply the migration with the read-only role named"), "{explanation}");

        split.migrate_by_hand(Some(&split.reader)).await;
        let store = store.reopen_with(without_migration).await;
        assert!(store.health().await.is_ready);
        split.close(store).await;
    }
}
