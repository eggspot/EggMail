use std::sync::Arc;
use std::time::Duration;

use eggmail_testkit::{ManualClock, PostgresDatabase};
use rustls::RootCertStore;
use time::macros::datetime;

use super::{OWNER_POOL_SIZE, PostgresPools};
use crate::engine::{Row, Session};
use crate::metrics;
use crate::options::{StorageBackend, StorageOptions};
use crate::postgres::errors::sql_state;
use crate::postgres::partitions::{DroppedPartitions, METADATA_TABLES};

const READ_ONLY_TRANSACTION: &str = "25006";

async fn connected(
    change: impl FnOnce(&mut StorageOptions, &PostgresDatabase),
) -> Option<(PostgresPools, PostgresDatabase)> {
    let database = PostgresDatabase::create().await?;
    let mut options = StorageOptions { backend: StorageBackend::Postgres, ..StorageOptions::default() };
    options.postgres.owner_connection_string = Some(database.connection_string());
    change(&mut options, &database);
    let clock = Arc::new(ManualClock::starting_at(datetime!(2026-10-12 12:30 UTC)));
    let pools = PostgresPools::connect(&options, &Arc::new(RootCertStore::empty()), clock).expect("pools");
    Some((pools, database))
}

async fn shown(session: &mut Session, setting: &str) -> String {
    let value = session.record(&format!("SHOW {setting}"), &[], Row::text).await;
    value.expect("the setting is readable").expect("the setting exists")
}

#[tokio::test]
async fn every_read_only_session_is_limited_and_cannot_write() {
    let Some((pools, database)) = connected(|options, database| {
        options.postgres.read_only_connection_string = Some(database.connection_string());
        options.postgres.read_only_idle_in_transaction_timeout = Duration::from_secs(7);
    })
    .await
    else {
        return;
    };
    for _ in 0..3 {
        let mut reader = pools.as_reader().await.expect("a connection").expect("a read-only pool");
        assert_eq!(shown(&mut reader, "statement_timeout").await, "5s");
        assert_eq!(shown(&mut reader, "idle_in_transaction_session_timeout").await, "7s");
        assert_eq!(shown(&mut reader, "default_transaction_read_only").await, "on");
        let refused = reader.execute("CREATE TABLE sneaky (a int)", &[]).await.expect_err("a write is refused");
        assert_eq!(sql_state(&refused), Some(READ_ONLY_TRANSACTION));
    }

    let mut runtime = pools.as_runtime().await.expect("a connection");
    assert_eq!(shown(&mut runtime, "statement_timeout").await, "30s");
    assert_eq!(shown(&mut runtime, "default_transaction_read_only").await, "off");
    drop(runtime);
    pools.close();
    database.remove().await;
}

#[tokio::test]
async fn partitions_are_dropped_over_a_single_connection() {
    let Some((pools, database)) = connected(|options, database| {
        options.postgres.owner_connection_string = Some(database.connection_string_with(&[("timeout", "5")]));
    })
    .await
    else {
        return;
    };
    let mut held = Vec::new();
    for _ in 1..OWNER_POOL_SIZE {
        held.push(pools.as_owner().await.expect("a connection"));
    }

    let dropped = pools.drop_partitions(&METADATA_TABLES, 0).await;
    assert_eq!(dropped.expect("one free connection is enough"), DroppedPartitions::default());
    drop(held);
    pools.close();
    database.remove().await;
}

#[tokio::test]
async fn waiting_for_a_connection_is_seen_and_giving_up_is_a_warning() {
    let Some((pools, database)) = connected(|options, database| {
        options.postgres.owner_connection_string = Some(database.connection_string_with(&[("timeout", "2")]));
        options.postgres.max_pool_size = 1;
    })
    .await
    else {
        return;
    };
    let held = pools.as_runtime().await.expect("a connection");
    let (waited, ()) = tokio::join!(pools.as_runtime(), async {
        tokio::task::yield_now().await;
        pools.sample();
        let pressure = pools.pressure();
        assert_eq!((pressure.waiting_requests, pressure.connections_in_use, pressure.max_pool_size), (1, 1, 1));
        assert!(!pressure.is_advisory);
        pools.update_gauges();
        let waiting = metrics::POOL_WAITING.series();
        let of_runtime = waiting.iter().find(|series| series.label_values == ["runtime"]);
        assert_eq!(of_runtime.expect("a series").value, 1);
        drop(held);
    });
    let held = waited.expect("the waiter gets the connection");
    let refused = pools.as_runtime().await.err().expect("the wait ends");
    assert_eq!(metrics::POOL_TIMEOUTS.series().iter().map(|series| series.value).sum::<u64>(), 1);
    assert!(refused.is_unavailable());
    assert!(refused.to_string().contains("no connection became free in time"), "{refused}");
    pools.sample();
    let pressure = pools.pressure();
    assert_eq!((pressure.waiting_requests, pressure.timeouts), (0, 1));
    assert!(pressure.is_advisory);
    drop(held);
    pools.close();
    database.remove().await;
}
