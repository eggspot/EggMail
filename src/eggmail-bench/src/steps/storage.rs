use std::env;
use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_storage::Storage;
use eggmail_storage::options::SqliteSyncMode;
use eggmail_testkit::Random;
use time::OffsetDateTime;

use crate::Result;
use crate::measure::Bench;
use crate::pipeline::POSTGRES_VARIABLE;
use crate::steps::queue::{accept_all, open_postgres, open_sqlite, record_all};

const WRITERS: [usize; 3] = [1, 8, 64];
const ACCEPTED_IN_A_BATCH: usize = 256;
const DELIVERED_IN_A_BATCH: usize = 100;
const LEASE: Duration = Duration::from_secs(60);
const SQLITE_MODES: [(SqliteSyncMode, &str); 3] = [
    (SqliteSyncMode::Off, "SQLite, sync off"),
    (SqliteSyncMode::Normal, "SQLite, sync normal"),
    (SqliteSyncMode::Full, "SQLite, sync full"),
];
const POSTGRES_MODES: [(&str, &str); 2] =
    [("off", "PostgreSQL, synchronous_commit off"), ("on", "PostgreSQL, synchronous_commit on")];

pub(super) async fn run(bench: &mut Bench) -> Result<()> {
    for (sync_mode, name) in SQLITE_MODES {
        let directory = tempfile::tempdir()?;
        let storage = open_sqlite(directory.path(), sync_mode).await?;
        measure(bench, &storage, name).await;
        storage.close().await;
    }

    let Ok(connection_string) = env::var(POSTGRES_VARIABLE) else {
        eprintln!("PostgreSQL is not measured: {POSTGRES_VARIABLE} is not set");
        return Ok(());
    };
    for (commit, name) in POSTGRES_MODES {
        let connection_string = format!("{connection_string};Options='-c synchronous_commit={commit}'");
        let storage = open_postgres(&connection_string, WRITERS[2] + 2).await?;
        measure(bench, &storage, name).await;
        storage.close().await;
    }

    Ok(())
}

async fn measure(bench: &mut Bench, storage: &Arc<Storage>, backend: &str) {
    let mut random = Random::new(1);
    let small = Bytes::from(random.bytes(2 * 1024));
    let large = Bytes::from(random.bytes(100 * 1024));
    let name = format!("storage: accept, claim and complete, {backend}");
    bench.measure_batches(&name, DELIVERED_IN_A_BATCH, async || deliver(storage, &small).await).await;
    for (raw, size) in [(&small, "2 KB"), (&large, "100 KB")] {
        for writers in WRITERS {
            let name = format!("storage: accept {size}, {writers} writers, {backend}");
            bench
                .measure_batches(&name, ACCEPTED_IN_A_BATCH, async || {
                    accept_all(storage, raw, ACCEPTED_IN_A_BATCH, writers).await;
                })
                .await;
        }
    }
}

async fn deliver(storage: &Arc<Storage>, raw: &Bytes) {
    accept_all(storage, raw, DELIVERED_IN_A_BATCH, 8).await;
    let claimed = storage.queue.claim("bench", DELIVERED_IN_A_BATCH, OffsetDateTime::now_utc(), LEASE).await;
    record_all(storage, &claimed.expect("the queue is readable"), 8).await;
}
