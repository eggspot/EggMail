use std::time::Duration;

use eggmail_storage::options::{StorageBackend, StorageOptions};
use eggmail_storage::{Storage, StorageEnvironment, StorageErrorKind, migration};
use eggmail_testkit::PostgresDatabase;

use crate::harness::{DAY, together};
use crate::postgres_support::{database, value, values};

const UNREACHABLE: &str = "Host=127.0.0.1;Port=1;Database=none;Username=none";

on_postgres_store! {
    async fn text_sorts_by_code_point_and_ids_are_uuids(store) {
        let client = database(&store).connect().await;
        let columns = "SELECT table_name || '.' || column_name FROM information_schema.columns \
            WHERE table_schema = 'public' AND table_name <> 'eggmail_schema_version'";
        let sorted_otherwise = format!("{columns} AND data_type = 'text' AND collation_name IS DISTINCT FROM 'C'");
        assert_eq!(values::<String>(&client, &sorted_otherwise).await, Vec::<String>::new());
        let other_ids = format!(
            "{columns} AND column_name LIKE '%\\_id' AND data_type <> 'uuid' \
             AND column_name NOT IN ('external_id', 'client_id', 'chunk_id', 'key_id')"
        );
        assert_eq!(values::<String>(&client, &other_ids).await, Vec::<String>::new());
    }

    async fn history_is_partitioned_by_day_and_mailbox_mail_by_mailbox(store) {
        let client = database(&store).connect().await;
        let sql = "SELECT relname::text || ' ' || partstrat::text FROM pg_partitioned_table \
            JOIN pg_class ON pg_class.oid = partrelid ORDER BY 1";
        let expected = [
            "mail_body h",
            "mail_contact h",
            "mail_folder h",
            "mail_folder_thread h",
            "mail_message h",
            "mail_removal h",
            "mail_search h",
            "message_content r",
            "message_event r",
            "message_index r",
            "message_raw_retained r",
            "message_recipient r",
        ];
        let mut found = values::<String>(&client, sql).await;
        found.sort();
        assert_eq!(found, expected);
    }

    async fn migrating_again_changes_nothing(store) {
        let client = database(&store).connect().await;
        for _ in 0..3 {
            store.open_another(|_| {}).await.close().await;
        }

        let versions = values::<i32>(&client, "SELECT version FROM eggmail_schema_version").await;
        let health = store.health().await;
        let expected = &health.details["schema_version_expected"];
        assert_eq!(&health.details["schema_version"], expected);
        assert_eq!(versions.len().to_string(), *expected);
        assert_eq!(versions.iter().max().map(ToString::to_string).as_ref(), Some(expected));
    }

    async fn several_first_starts_at_once_migrate_an_empty_database_once(store) {
        let empty = PostgresDatabase::create().await.expect("a second database");
        let starts = together((0..6).map(|_| {
            let connection = empty.connection_string();
            store.try_open_another(|options| options.postgres.owner_connection_string = Some(connection))
        }));
        for started in starts.await {
            started.expect("the store opens").close().await;
        }

        let client = empty.connect().await;
        assert_eq!(value::<i64>(&client, "SELECT count(*) FROM eggmail_schema_version").await, 2);
        empty.remove().await;
    }

    async fn the_index_for_claiming_inbound_mail_holds_only_waiting_rows(store) {
        let client = database(&store).connect().await;
        let sql = "SELECT indexdef FROM pg_indexes WHERE indexname = 'ix_inbound_message_action_next_attempt_at_id'";
        let definition: String = value(&client, sql).await;
        assert!(definition.contains("(action_state = 0)"), "{definition}");
    }
}

fn granted(script: &str, privileges: &str, role: &str) -> Vec<String> {
    let (start, end) = (format!("  GRANT {privileges} ON "), format!(" TO {role};"));
    let granted = script.lines().filter_map(|line| line.strip_prefix(&start)?.strip_suffix(&end));
    granted.map(str::to_owned).collect()
}

#[test]
fn the_script_is_one_block_that_can_run_again() {
    let script = migration::script(Some("app user"), None).expect("a script");
    assert!(script.starts_with("-- EggMail schema migration"));
    assert_eq!(script.matches("DO $eggmail_migrate$").count(), 1);
    for part in [
        "pg_advisory_xact_lock",
        "CREATE TABLE IF NOT EXISTS eggmail_schema_version",
        "\"app user\"",
        "ALTER DEFAULT PRIVILEGES",
    ] {
        assert!(script.contains(part), "{part}");
    }

    assert!(!migration::script(None, None).expect("a script").contains("GRANT"));
}

#[test]
fn the_script_lets_the_read_only_role_read_only_history_and_statistics() {
    let script = migration::script(Some("app"), Some("dash board")).expect("a script");
    let tables = migration::READ_ONLY_TABLES.join(", ");
    assert_eq!(script.matches("\"dash board\"").count(), 2);
    assert_eq!(granted(&script, "USAGE", "\"dash board\""), ["SCHEMA public"]);
    assert_eq!(granted(&script, "SELECT", "\"dash board\""), [tables]);
    assert_eq!(script.matches("DO $eggmail_migrate$").count(), 1);
    assert!(!migration::script(Some("app"), None).expect("a script").contains("dash board"));
}

#[test]
fn a_role_name_that_could_end_the_script_early_is_refused() {
    let hostile = "x$eggmail_migrate$; DROP TABLE tenant; --";
    for (runtime, read_only) in [(Some(hostile), None), (Some("app"), Some(hostile))] {
        let error = migration::script(runtime, read_only).expect_err("the name is refused");
        assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
    }
}

type Mistake = fn(&mut StorageOptions);

#[tokio::test]
async fn options_out_of_range_are_refused_before_any_connection_is_made() {
    let mistakes: [(&str, Mistake); 14] = [
        ("no connection", |options| options.postgres.runtime_connection_string = None),
        ("no pool", |options| options.postgres.max_pool_size = 0),
        ("no batch", |options| options.postgres.retention_delete_batch_size = 0),
        ("no command time", |options| options.postgres.command_timeout = Duration::ZERO),
        ("no read time", |options| options.postgres.read_only_statement_timeout = Duration::ZERO),
        ("no idle time", |options| options.postgres.read_only_idle_in_transaction_timeout = Duration::ZERO),
        ("no read pool", |options| options.postgres.read_only_max_pool_size = 0),
        ("a reader without a name", |options| {
            options.postgres.read_only_connection_string = Some("Host=127.0.0.1;Database=x".to_owned());
        }),
        ("short content retention", |options| options.content.retention_days = 3),
        ("sampling too often", |options| options.postgres.pressure_sample_interval = Duration::from_millis(500)),
        ("a window without a sample", |options| {
            options.postgres.pressure_sample_interval = Duration::from_secs(10);
            options.postgres.pressure_window = Duration::from_secs(5);
        }),
        ("too many samples", |options| {
            options.postgres.pressure_sample_interval = Duration::from_secs(1);
            options.postgres.pressure_window = Duration::from_secs(4097);
        }),
        ("no share", |options| options.postgres.pressure_waiting_percent = 0),
        ("more than everything", |options| options.postgres.pressure_waiting_percent = 101),
    ];
    for (name, mistake) in mistakes {
        let mut options = StorageOptions { backend: StorageBackend::Postgres, ..StorageOptions::default() };
        options.postgres.runtime_connection_string = Some(UNREACHABLE.to_owned());
        mistake(&mut options);
        let refused = Storage::open(options, StorageEnvironment::default()).await.err();
        assert_eq!(refused.map(|error| error.kind()), Some(StorageErrorKind::InvalidInput), "{name}");
    }
}

#[test]
fn a_very_long_sample_interval_is_accepted() {
    let mut options = StorageOptions::default();
    options.postgres.pressure_sample_interval = 10_000 * DAY;
    options.postgres.pressure_window = 20_000 * DAY;
    options.validate().expect("the options are in range");
}
