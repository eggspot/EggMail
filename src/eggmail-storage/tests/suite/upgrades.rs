use std::fs;
use std::path::Path;

use eggmail_core::ids;
use eggmail_storage::Storage;
use eggmail_storage::records::DashboardRole;
use eggmail_testkit::PostgresDatabase;
use uuid::Uuid;

use crate::company::second_factor;
use crate::harness::{START, TENANT_A};
use crate::postgres_support::value;

const ANNA: Uuid = Uuid::from_u128(0x0c00_0000_0000_4000_8000_0000_0000_000c);
const POLICY: &str = r#"{"shortestPassword":12}"#;
const FIRST_POSTGRES: &str = include_str!("../../src/schema/postgres/v001_initial.sql");
const FIRST_SQLITE: [(&str, &str); 5] = [
    ("config.db", include_str!("../../src/schema/sqlite/v001_config.sql")),
    ("history.db", include_str!("../../src/schema/sqlite/v001_history.sql")),
    ("mail.db", include_str!("../../src/schema/sqlite/v001_mail.sql")),
    ("queue.db", include_str!("../../src/schema/sqlite/v001_queue.sql")),
    ("stats.db", include_str!("../../src/schema/sqlite/v001_stats.sql")),
];

fn make_first_files(folder: &Path) {
    fs::create_dir_all(folder).expect("the folder is made");
    for (name, script) in FIRST_SQLITE {
        let connection = rusqlite::Connection::open(folder.join(name)).expect("the file opens");
        connection.execute_batch(script).expect("the first schema is valid");
        connection.execute_batch("PRAGMA user_version = 1").expect("the version is written");
        if name == "config.db" {
            let created_at = START.unix_timestamp() * 1000;
            let tenant = "INSERT INTO tenant (id, name, slug, enabled, created_at, store_attachments) \
                VALUES (?1, 'Acme', 'acme', 1, ?2, 0)";
            connection.execute(tenant, (TENANT_A.as_bytes(), created_at)).expect("the tenant is written");
            let user = "INSERT INTO dashboard_user (id, user_name, password_hash, role, tenant_id, enabled, created_at) \
                VALUES (?1, 'anna', 'hash', 0, ?2, 1, ?3)";
            let parameters = (ANNA.as_bytes(), TENANT_A.as_bytes(), created_at);
            connection.execute(user, parameters).expect("the user is written");
        }
    }
}

async fn is_upgraded(storage: &Storage) {
    let config = &storage.config;
    let tenant = config.tenant(TENANT_A).await.expect("readable").expect("the tenant is kept");
    assert_eq!((tenant.name.as_str(), tenant.policy_json, tenant.created_at), ("Acme", None, START));
    let anna = config.find_dashboard_user("anna").await.expect("readable").expect("the user is kept");
    assert_eq!((anna.id, anna.role, anna.has_second_factor), (ANNA, DashboardRole::Tenant, false));
    assert_eq!((anna.display_name, anna.scopes), (None, None));

    assert!(config.set_tenant_policy(TENANT_A, POLICY).await.expect("saved"));
    config.add_second_factor(&second_factor(ANNA, 1), &[]).await.expect("saved");
    storage.mail.ensure_mailbox(TENANT_A, ids::new_id(), START).await.expect("the mailbox is created");
}

on_sqlite_store! {
    async fn files_of_the_first_version_are_upgraded_after_a_copy(store) {
        let folder = store.directory().join("older");
        make_first_files(&folder);
        let upgraded = store.open_another(|options| options.sqlite.data_directory.clone_from(&folder)).await;
        is_upgraded(&upgraded).await;
        upgraded.close().await;

        let copies = fs::read_dir(folder.join("backups")).expect("a copy is made");
        let copies: Vec<_> = copies.map(|copy| copy.expect("readable").path()).collect();
        let [copy] = copies.as_slice() else {
            panic!("one copy is expected: {copies:?}");
        };
        for (name, _) in FIRST_SQLITE {
            let version = |path: &Path| {
                let connection = rusqlite::Connection::open(path).expect("the file opens");
                connection.query_row("PRAGMA user_version", [], |row| row.get::<_, i64>(0)).expect("a version")
            };
            assert_eq!((version(&copy.join(name)), version(&folder.join(name))), (1, 2), "{name}");
        }

        let again = store.open_another(|options| options.sqlite.data_directory.clone_from(&folder)).await;
        let kept = again.config.tenant(TENANT_A).await.expect("readable").expect("the tenant is kept");
        assert_eq!(kept.policy_json.as_deref(), Some(POLICY));
        again.close().await;
        assert_eq!(fs::read_dir(folder.join("backups")).expect("readable").count(), 1, "nothing more to copy");
    }

    async fn the_copy_can_be_left_out(store) {
        let folder = store.directory().join("older");
        make_first_files(&folder);
        let upgraded = store.open_another(|options| {
            options.sqlite.data_directory.clone_from(&folder);
            options.sqlite.copy_before_upgrade = false;
        });
        let upgraded = upgraded.await;
        is_upgraded(&upgraded).await;
        upgraded.close().await;
        assert!(!folder.join("backups").exists());
    }
}

on_postgres_store! {
    async fn a_database_of_the_first_version_is_upgraded(store) {
        let database = PostgresDatabase::create().await.expect("a second database");
        let client = database.connect().await;
        let first = format!("DO $first$\nBEGIN\n{FIRST_POSTGRES}\nEND\n$first$;");
        client.batch_execute(&first).await.expect("the first schema is valid");
        let rows = format!(
            "CREATE TABLE eggmail_schema_version (version integer PRIMARY KEY, description text NOT NULL, \
                 applied_at timestamptz NOT NULL DEFAULT now());
             INSERT INTO eggmail_schema_version (version, description) VALUES (1, 'initial');
             INSERT INTO tenant (id, name, slug, enabled, created_at, store_attachments)
                 VALUES ('{TENANT_A}', 'Acme', 'acme', true, to_timestamp({at}), false);
             INSERT INTO dashboard_user (id, user_name, password_hash, role, tenant_id, enabled, created_at)
                 VALUES ('{ANNA}', 'anna', 'hash', 0, '{TENANT_A}', true, to_timestamp({at}));",
            at = START.unix_timestamp()
        );
        client.batch_execute(&rows).await.expect("the rows are written");
        let connection = database.connection_string();
        let upgraded = store.open_another(|options| options.postgres.owner_connection_string = Some(connection)).await;
        is_upgraded(&upgraded).await;
        upgraded.close().await;
        assert_eq!(value::<i32>(&client, "SELECT max(version) FROM eggmail_schema_version").await, 2);
        drop(client);
        database.remove().await;
    }
}
