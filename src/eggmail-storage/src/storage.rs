use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::{BoxFuture, Clock, LogLevel, MtaLog, NullLog, SystemClock};
use rustls::RootCertStore;
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior};

use crate::engine::Database;
use crate::error::Result;
use crate::instants;
use crate::options::{StorageBackend, StorageOptions};
use crate::postgres::pressure::PostgresPressure;
use crate::sqlite::files::QuarantinedFile;
use crate::sqlite::pressure::SqlitePressure;
use crate::stores::config::ConfigStore;
use crate::stores::history::HistoryStore;
use crate::stores::inbound_messages::InboundMessageStore;
use crate::stores::mail::MailStore;
use crate::stores::maintenance::Maintenance;
use crate::stores::object_bodies::ObjectBodyStore;
use crate::stores::queue::QueueStore;
use crate::stores::replicas::ReplicaCoordination;
use crate::stores::shared::Shared;
use crate::stores::statistics::StatisticsStore;
use crate::stores::webhooks::WebhookOutbox;
use crate::transfer::StorageTransfer;

#[derive(Clone)]
pub struct StorageEnvironment {
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub trusted_roots: Arc<RootCertStore>,
}

impl Default for StorageEnvironment {
    fn default() -> Self {
        Self {
            clock: Arc::new(SystemClock),
            log: Arc::new(NullLog),
            trusted_roots: Arc::new(RootCertStore::empty()),
        }
    }
}

pub struct Storage {
    pub config: ConfigStore,
    pub queue: QueueStore,
    pub webhooks: WebhookOutbox,
    pub history: HistoryStore,
    pub statistics: StatisticsStore,
    pub inbound: InboundMessageStore,
    pub mail: MailStore,
    pub bodies: ObjectBodyStore,
    pub maintenance: Maintenance,
    pub transfer: StorageTransfer,
    pub coordination: Option<ReplicaCoordination>,
    shared: Arc<Shared>,
    stop: watch::Sender<bool>,
    background: Mutex<Vec<JoinHandle<()>>>,
}

impl Storage {
    pub async fn open(options: StorageOptions, environment: StorageEnvironment) -> Result<Self> {
        options.validate()?;
        let clock = Arc::clone(&environment.clock);
        let database = match options.backend {
            StorageBackend::Sqlite => Database::open_sqlite(&options, false, clock).await?,
            StorageBackend::Postgres => Database::connect_postgres(&options, &environment.trusted_roots, clock)?,
        };
        Self::start(database, options, environment).await
    }

    pub async fn open_in_memory(options: StorageOptions, environment: StorageEnvironment) -> Result<Self> {
        let options = StorageOptions { backend: StorageBackend::Sqlite, ..options };
        options.validate()?;
        let database = Database::open_sqlite(&options, true, Arc::clone(&environment.clock)).await?;
        Self::start(database, options, environment).await
    }

    pub async fn migrate(options: &StorageOptions, environment: &StorageEnvironment) -> Result<()> {
        options.validate()?;
        let database =
            Database::connect_postgres(options, &environment.trusted_roots, Arc::clone(&environment.clock))?;
        let migrated = match database.as_postgres() {
            Some(pools) => pools.migrate().await,
            None => Ok(()),
        };
        database.close().await;
        migrated
    }

    pub fn options(&self) -> &StorageOptions {
        &self.shared.options
    }

    pub fn quarantined_files(&self) -> &[QuarantinedFile] {
        self.shared.database.as_sqlite().map_or(&[], |files| files.quarantined())
    }

    pub fn sqlite_pressure(&self) -> Option<SqlitePressure> {
        self.shared.database.as_sqlite().map(|files| files.pressure())
    }

    pub fn postgres_pressure(&self) -> Option<PostgresPressure> {
        self.shared.database.as_postgres().map(|pools| pools.pressure())
    }

    pub fn update_gauges(&self) {
        if let Some(files) = self.shared.database.as_sqlite() {
            files.update_gauges();
        }

        if let Some(pools) = self.shared.database.as_postgres() {
            pools.update_gauges();
        }
    }

    pub async fn back_up(&self, directory: &std::path::Path) -> Result<Option<PathBuf>> {
        self.maintenance.back_up(directory).await
    }

    pub async fn close(&self) {
        self.stop.send_replace(true);
        let background = std::mem::take(&mut *self.background.lock().unwrap_or_else(PoisonError::into_inner));
        if background.is_empty() {
            return;
        }

        for task in background {
            let _ = task.await;
        }

        if let Err(error) = self.statistics.flush().await {
            self.shared.write_log(LogLevel::Error, "Final statistics flush failed.", Some(&error));
        }

        self.shared.database.close().await;
    }

    async fn start(database: Database, options: StorageOptions, environment: StorageEnvironment) -> Result<Self> {
        let StorageEnvironment { clock, log, .. } = environment;
        let shared = Arc::new(Shared::new(database, options, clock, log));
        if let Err(error) = prepare(&shared).await {
            shared.database.close().await;
            return Err(error);
        }

        let (stop, stopped) = watch::channel(false);
        let background = start_background(&shared, &stopped);
        Ok(Self {
            config: ConfigStore::new(Arc::clone(&shared)),
            queue: QueueStore::new(Arc::clone(&shared)),
            webhooks: WebhookOutbox::new(Arc::clone(&shared)),
            history: HistoryStore::new(Arc::clone(&shared)),
            statistics: StatisticsStore::new(Arc::clone(&shared)),
            inbound: InboundMessageStore::new(Arc::clone(&shared)),
            mail: MailStore::new(Arc::clone(&shared)),
            bodies: ObjectBodyStore::new(Arc::clone(&shared)),
            maintenance: Maintenance::new(Arc::clone(&shared)),
            transfer: StorageTransfer::new(Arc::clone(&shared)),
            coordination: shared
                .database
                .as_postgres()
                .map(|_| ReplicaCoordination::new(Arc::clone(&shared))),
            shared,
            stop,
            background: Mutex::new(background),
        })
    }
}

async fn prepare(shared: &Arc<Shared>) -> Result<()> {
    warn_about_files(shared);
    prepare_postgres(shared).await?;
    let state = ConfigStore::new(Arc::clone(shared)).switch_state().await?;
    shared.gate.apply(state.as_ref());
    if let Some(reason) = shared.gate.reason() {
        shared.write_log(LogLevel::Warning, &reason, None);
    } else if shared.database.as_sqlite().is_some() {
        let queue = QueueStore::new(Arc::clone(shared));
        queue.clear_all_leases().await?;
        queue.reconcile_spool().await?;
    }

    Ok(())
}

async fn prepare_postgres(shared: &Shared) -> Result<()> {
    let Some(pools) = shared.database.as_postgres() else {
        return Ok(());
    };
    if shared.options.postgres.auto_migrate {
        pools.migrate().await?;
    }

    pools.require_current_schema().await?;
    pools.require_readable_history().await?;
    if shared.options.records_history() {
        let today = instants::day_number(shared.clock.now());
        let ahead = i64::from(shared.options.postgres.partitions_ahead_days.max(1));
        pools.create_partitions(today - 1, today + ahead).await?;
    }

    if pools.roles.is_single {
        let warning = "One PostgreSQL connection string serves as both owner and runtime role. Use separate roles \
            (Postgres:OwnerConnectionString / RuntimeConnectionString) so the application cannot alter the schema.";
        shared.write_log(LogLevel::Warning, warning, None);
    }

    Ok(())
}

fn warn_about_files(shared: &Shared) {
    let Some(files) = shared.database.as_sqlite() else {
        return;
    };
    for file in files.quarantined() {
        let message = format!(
            "{} failed its integrity check ({}); moved to {} and starting with an empty file.",
            file.file,
            file.problem,
            file.directory.display()
        );
        shared.write_log(LogLevel::Error, &message, None);
    }

    let without_sync = files.without_sync();
    if !without_sync.is_empty() {
        let warning = format!(
            "SQLite files run with synchronous=OFF ({}): a process kill is safe, but an operating system crash or \
             power loss can CORRUPT them and lose queued mail already acknowledged with 250. Use \
             Sqlite:SyncMode=Normal or Full, or the PostgreSQL backend, if you need power-loss safety.",
            without_sync.join(", ")
        );
        shared.write_log(LogLevel::Warning, &warning, None);
    }

    if shared.options.sqlite.queue_persistence == crate::options::QueuePersistence::Memory {
        let warning = "Sqlite:QueuePersistence=Memory: accepted mail is held in memory and lost on restart.";
        shared.write_log(LogLevel::Warning, warning, None);
    }
}

fn start_background(shared: &Arc<Shared>, stopped: &watch::Receiver<bool>) -> Vec<JoinHandle<()>> {
    let postgres = &shared.options.postgres;
    let flush_interval = match shared.options.backend {
        StorageBackend::Sqlite => shared.options.sqlite.stats_flush_interval,
        StorageBackend::Postgres => postgres.stats_flush_interval,
    };
    let sample_interval = shared.database.as_postgres().map_or(Duration::ZERO, |_| postgres.pressure_sample_interval);
    let flushed = Arc::clone(shared);
    let sampled = Arc::clone(shared);
    vec![
        tokio::spawn(repeat(flush_interval, stopped.clone(), move || {
            let shared = Arc::clone(&flushed);
            Box::pin(async move {
                if let Err(error) = StatisticsStore::new(Arc::clone(&shared)).flush().await {
                    let message = "Statistics flush failed; the counters are kept and retried.";
                    shared.write_log(LogLevel::Error, message, Some(&error));
                }
            })
        })),
        tokio::spawn(repeat(sample_interval, stopped.clone(), move || {
            let shared = Arc::clone(&sampled);
            Box::pin(async move {
                if let Some(pools) = shared.database.as_postgres() {
                    pools.sample();
                }
            })
        })),
    ]
}

async fn repeat(
    interval: Duration,
    mut stopped: watch::Receiver<bool>,
    work: impl Fn() -> BoxFuture<'static, ()> + Send,
) {
    if interval.is_zero() {
        return;
    }

    let mut timer = tokio::time::interval_at(Instant::now() + interval, interval);
    timer.set_missed_tick_behavior(MissedTickBehavior::Delay);
    loop {
        tokio::select! {
            _ = timer.tick() => work().await,
            _ = stopped.changed() => return,
        }
    }
}
