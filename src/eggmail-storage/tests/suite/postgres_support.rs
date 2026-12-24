use std::time::Duration;

use eggmail_storage::Storage;
use eggmail_storage::records::MaintenanceReport;
use eggmail_testkit::PostgresDatabase;
use time::OffsetDateTime;
use tokio_postgres::Client;
use tokio_postgres::types::FromSqlOwned;

use crate::harness::TestStore;

pub(crate) const METADATA_TABLES: [&str; 3] = ["message_event", "message_index", "message_recipient"];
pub(crate) const CONTENT_TABLES: [&str; 2] = ["message_content", "message_raw_retained"];

pub(crate) fn history_tables() -> impl Iterator<Item = &'static str> {
    METADATA_TABLES.into_iter().chain(CONTENT_TABLES)
}

pub(crate) fn database(store: &TestStore) -> &PostgresDatabase {
    store.database.as_deref().expect("the store is on PostgreSQL")
}

pub(crate) async fn run(client: &Client, sql: &str) {
    client.batch_execute(sql).await.unwrap_or_else(|error| panic!("{sql}: {error}"));
}

pub(crate) async fn value<T: FromSqlOwned>(client: &Client, sql: &str) -> T {
    client.query_one(sql, &[]).await.unwrap_or_else(|error| panic!("{sql}: {error}")).get(0)
}

pub(crate) async fn values<T: FromSqlOwned>(client: &Client, sql: &str) -> Vec<T> {
    let rows = client.query(sql, &[]).await.unwrap_or_else(|error| panic!("{sql}: {error}"));
    rows.iter().map(|row| row.get(0)).collect()
}

pub(crate) async fn refusal(client: &Client, sql: &str) -> String {
    let error = client.batch_execute(sql).await.expect_err(sql);
    let state = error.code().map(|state| state.code().to_owned());
    client.batch_execute("ROLLBACK").await.expect("the refused transaction ends");
    state.unwrap_or_else(|| panic!("{sql}: {error}"))
}

pub(crate) fn partition(table: &str, at: OffsetDateTime) -> String {
    format!("{table}_p{:04}{:02}{:02}", at.year(), u8::from(at.month()), at.day())
}

pub(crate) async fn partitions_of(client: &Client, table: &str) -> Vec<String> {
    let sql = format!(
        "SELECT c.relname::text FROM pg_inherits i JOIN pg_class c ON c.oid = i.inhrelid \
         WHERE i.inhparent = '{table}'::regclass ORDER BY 1"
    );
    values(client, &sql).await
}

pub(crate) async fn table_exists(client: &Client, name: &str) -> bool {
    value(client, &format!("SELECT to_regclass('{name}') IS NOT NULL")).await
}

pub(crate) async fn with_pool(store: &TestStore, connections: usize) -> Storage {
    let patient = database(store).connection_string_with(&[("timeout", "60")]);
    store
        .open_another(|options| {
            options.postgres.owner_connection_string = Some(patient);
            options.postgres.max_pool_size = connections;
        })
        .await
}

pub(crate) fn report_of<'r>(reports: &'r [MaintenanceReport], job: &str) -> &'r MaintenanceReport {
    reports.iter().find(|report| report.job == job).unwrap_or_else(|| panic!("{job} did not run: {reports:?}"))
}

pub(crate) async fn waiting_detach(observer: &Client) -> i32 {
    let sql = "SELECT pid FROM pg_stat_activity WHERE datname = current_database() \
        AND wait_event_type = 'Lock' AND query LIKE '%DETACH PARTITION%'";
    for _ in 0..2000 {
        if let Some(process_id) = values(observer, sql).await.first() {
            return *process_id;
        }

        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    let running = "SELECT concat_ws(' | ', state, wait_event_type, wait_event, query) FROM pg_stat_activity \
        WHERE datname = current_database()";
    panic!("no detach is waiting: {:#?}", values::<String>(observer, running).await);
}
