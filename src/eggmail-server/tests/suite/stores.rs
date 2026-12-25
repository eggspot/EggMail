use std::future::Future;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eggmail_core::clock::Clock as _;
use eggmail_core::{BoxFuture, futures, ids};
use eggmail_storage::options::{SqliteSyncMode, StorageBackend, StorageOptions};
use eggmail_storage::records::Tenant;
use eggmail_storage::{Storage, StorageEnvironment};
use eggmail_testkit::{ManualClock, PostgresDatabase, RecordedLog, accelerated};
use tempfile::TempDir;
use time::OffsetDateTime;
use time::macros::datetime;

pub(crate) const START: OffsetDateTime = datetime!(2026-10-12 12:30 UTC);
pub(crate) const SECOND: Duration = Duration::from_secs(1);
pub(crate) const MINUTE: Duration = Duration::from_secs(60);
pub(crate) const HOUR: Duration = Duration::from_secs(60 * 60);
pub(crate) const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const TEST_TIMEOUT: Duration = Duration::from_secs(180);
const TIME_TO_STOP: Duration = Duration::from_secs(60);

macro_rules! run_on {
    ($name:ident, $store:ident, $body:block, $($variant:ident: $place:ident;)+) => {
        mod $name {
            use super::*;

            async fn scenario($store: $crate::stores::TestStore) $body

            $(#[test]
            fn $variant() {
                $crate::stores::run($crate::stores::Kind::$place, scenario);
            })+
        }
    };
}

macro_rules! on_both_stores {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            sqlite: Sqlite;
            postgres: Postgres;
        })+
    };
}

macro_rules! on_sqlite_store {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            sqlite: Sqlite;
        })+
    };
}

macro_rules! on_postgres_store {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            postgres: Postgres;
        })+
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Sqlite,
    Postgres,
}

pub(crate) fn run<F: Future<Output = ()>>(kind: Kind, scenario: impl FnOnce(TestStore) -> F) {
    let runtime =
        tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("a runtime starts");
    let directory = TempDir::new().expect("a temporary folder");
    runtime.block_on(async {
        let database = match kind {
            Kind::Postgres => match PostgresDatabase::create().await {
                Some(database) => Some(Arc::new(database)),
                None => return,
            },
            Kind::Sqlite => None,
        };
        let store = TestStore::open(database.clone(), directory.path()).await;
        let time_limit = TEST_TIMEOUT * u32::try_from(accelerated::scaled(1)).unwrap_or(u32::MAX);
        tokio::time::timeout(time_limit, scenario(store)).await.expect("the test finishes in time");
        if let Some(database) = database.and_then(Arc::into_inner) {
            database.remove().await;
        }
    });
    stop(runtime);
    remove_when_closed(directory.path());
}

fn stop(runtime: tokio::runtime::Runtime) {
    let started = Instant::now();
    runtime.shutdown_timeout(TIME_TO_STOP);
    assert!(started.elapsed() < TIME_TO_STOP, "a blocking task of the test never ended\n{}", stacks_of_threads());
}

fn stacks_of_threads() -> String {
    let Some(script) = std::env::var_os("EGGMAIL_STACKS_SCRIPT") else {
        return "set EGGMAIL_STACKS_SCRIPT to .github/scripts/stacks-of.sh to see what it does".to_owned();
    };
    let output = Command::new("bash").arg(script).arg(std::process::id().to_string()).output();
    output.map(|output| String::from_utf8_lossy(&output.stdout).into_owned()).unwrap_or_else(|error| error.to_string())
}

fn remove_when_closed(directory: &Path) {
    for _ in 0..100 {
        if std::fs::remove_dir_all(directory).is_ok() || !directory.exists() {
            return;
        }

        std::thread::sleep(Duration::from_millis(20));
    }
}

pub(crate) struct TestStore {
    pub(crate) storage: Arc<Storage>,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) log: Arc<RecordedLog>,
    pub(crate) options: StorageOptions,
    pub(crate) database: Option<Arc<PostgresDatabase>>,
    directory: PathBuf,
}

impl Deref for TestStore {
    type Target = Storage;

    fn deref(&self) -> &Storage {
        &self.storage
    }
}

impl TestStore {
    async fn open(database: Option<Arc<PostgresDatabase>>, directory: &Path) -> Self {
        let mut options = StorageOptions::default();
        options.sqlite.data_directory = directory.join("data");
        options.sqlite.sync_mode = SqliteSyncMode::Off;
        options.sqlite.config_sync_mode = SqliteSyncMode::Off;
        options.sqlite.stats_flush_interval = Duration::ZERO;
        options.postgres.stats_flush_interval = Duration::ZERO;
        options.postgres.partitions_ahead_days = 1;
        options.postgres.max_pool_size = 8;
        if let Some(database) = &database {
            options.backend = StorageBackend::Postgres;
            options.postgres.owner_connection_string = Some(database.connection_string());
        }

        let clock = Arc::new(ManualClock::starting_at(START));
        let log = Arc::new(RecordedLog::default());
        let storage = Arc::new(open_storage(&options, &clock, &log).await);
        Self { storage, clock, log, options, database, directory: directory.to_path_buf() }
    }

    pub(crate) async fn reopen(self) -> Self {
        self.reopen_with(|_| {}).await
    }

    pub(crate) async fn reopen_with(mut self, change: impl FnOnce(&mut StorageOptions)) -> Self {
        self.storage.close().await;
        change(&mut self.options);
        self.storage = Arc::new(open_storage(&self.options, &self.clock, &self.log).await);
        self
    }

    pub(crate) async fn open_another(&self) -> Storage {
        open_storage(&self.options, &self.clock, &self.log).await
    }

    pub(crate) async fn twin(&self) -> Self {
        Self {
            storage: Arc::new(self.open_another().await),
            clock: Arc::clone(&self.clock),
            log: Arc::clone(&self.log),
            options: self.options.clone(),
            database: self.database.clone(),
            directory: self.directory.clone(),
        }
    }

    pub(crate) fn now(&self) -> OffsetDateTime {
        self.clock.now()
    }

    pub(crate) fn directory(&self) -> &Path {
        &self.directory
    }

    pub(crate) fn write_file(&self, name: &str, content: impl AsRef<[u8]>) -> PathBuf {
        let path = self.directory.join(name);
        std::fs::write(&path, content).expect("a file can be written");
        path
    }

    pub(crate) fn logged(&self) -> Vec<String> {
        lines_of(&self.log)
    }

    pub(crate) async fn add_tenant(&self, name: &str, created_at: OffsetDateTime, enabled: bool) -> Tenant {
        let tenant = Tenant {
            id: ids::new_id(),
            name: name.to_owned(),
            slug: name.to_lowercase(),
            enabled,
            created_at,
            store_attachments: false,
            external_id: None,
            quota_bytes: None,
            policy_json: None,
            sending_address_id: None,
        };
        self.config.upsert_tenant(&tenant).await.expect("the tenant is saved");
        tenant
    }

    pub(crate) async fn lease_is_free(&self, name: &str) -> bool {
        let lease = self.config.acquire_lease(name, "next-start", MINUTE, self.now()).await;
        lease.expect("the lease table is readable").is_some()
    }
}

pub(crate) fn lines_of(log: &RecordedLog) -> Vec<String> {
    let entries = log.entries().into_iter();
    entries.map(|entry| format!("{:?} {}: {}", entry.level, entry.source, entry.message)).collect()
}

async fn open_storage(options: &StorageOptions, clock: &Arc<ManualClock>, log: &Arc<RecordedLog>) -> Storage {
    let environment = StorageEnvironment {
        clock: Arc::clone(clock) as _,
        log: Arc::clone(log) as _,
        ..StorageEnvironment::default()
    };
    Storage::open(options.clone(), environment).await.expect("the store opens")
}

pub(crate) async fn together<F: Future + Send>(work: impl IntoIterator<Item = F>) -> Vec<F::Output> {
    futures::join_all(work.into_iter().map(|future| -> BoxFuture<'_, F::Output> { Box::pin(future) })).await
}

pub(crate) fn only<T: std::fmt::Debug>(mut items: Vec<T>) -> T {
    assert_eq!(items.len(), 1, "one item is expected: {items:?}");
    items.remove(0)
}
