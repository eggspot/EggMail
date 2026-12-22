mod copies;
pub mod metrics;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_observability::metric_catalog::{ObservedMetric, single};
use eggmail_storage::options::StorageBackend;
use eggmail_storage::{Storage, StorageError};
use time::OffsetDateTime;
use tokio::time::{MissedTickBehavior, interval_at};

use self::copies::BackupFolder;
use crate::settings::storage::BackupSettings;

const FIRST_CHECK: Duration = Duration::from_mins(1);
const CHECK_INTERVAL: Duration = Duration::from_mins(10);
const LOG_SOURCE: &str = "backup";

pub struct ScheduledBackups {
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    folder: BackupFolder,
    interval: Duration,
    copies_kept: usize,
    last_success: Mutex<Option<OffsetDateTime>>,
    has_warned_about_the_future: AtomicBool,
}

impl ScheduledBackups {
    pub fn of_settings(
        settings: &BackupSettings,
        storage: Arc<Storage>,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Option<Self> {
        let options = storage.options();
        if !settings.enabled || options.backend != StorageBackend::Sqlite {
            return None;
        }

        let directory = settings.directory.clone().unwrap_or_else(|| options.sqlite.data_directory.join("backups"));
        let backups = Self {
            storage,
            clock,
            log,
            folder: BackupFolder::new(directory),
            interval: settings.interval,
            copies_kept: settings.copies_kept,
            last_success: Mutex::default(),
            has_warned_about_the_future: AtomicBool::default(),
        };
        backups.look_for_the_newest();
        Some(backups)
    }

    pub fn last_success(&self) -> Option<OffsetDateTime> {
        *self.last_success_slot()
    }

    pub fn metric(self: &Arc<Self>) -> ObservedMetric {
        let backups = Arc::clone(self);
        ObservedMetric::gauge(metrics::LAST_SUCCESS, move || {
            backups.last_success().map(|at| single(at.unix_timestamp())).unwrap_or_default()
        })
    }

    pub async fn run(self: Arc<Self>) {
        let mut ticks = interval_at(tokio::time::Instant::now() + FIRST_CHECK, CHECK_INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.back_up_when_due().await {
                self.log.write(LogLevel::Error, LOG_SOURCE, "backup failed", Some(&error));
            }
        }
    }

    pub async fn back_up_when_due(self: &Arc<Self>) -> Result<Option<PathBuf>, StorageError> {
        let now = self.clock.now();
        let newest = self.on_disk(|backups| {
            backups.sweep_interrupted();
            backups.look_for_the_newest()
        });
        if newest.await?.is_some_and(|newest| now - newest < self.interval) {
            return Ok(None);
        }

        let written = self.storage.back_up(self.folder.path()).await;
        let written = written.inspect_err(|_| metrics::RUNS.add_for(&["failed"], 1))?;
        let Some(path) = written else {
            return Ok(None);
        };
        metrics::RUNS.add_for(&["success"], 1);
        self.note_success(now);
        self.inform(&format!("backup written to {}", path.display()));
        self.on_disk(Self::prune).await?;
        Ok(Some(path))
    }

    async fn on_disk<T: Send + 'static>(
        self: &Arc<Self>,
        work: impl FnOnce(&Self) -> T + Send + 'static,
    ) -> Result<T, StorageError> {
        let backups = Arc::clone(self);
        tokio::task::spawn_blocking(move || work(&backups))
            .await
            .map_err(|error| StorageError::failed("The backup stopped unexpectedly.").caused_by(error))
    }

    fn look_for_the_newest(&self) -> Option<OffsetDateTime> {
        let found = self.folder.copies(self.clock.now());
        if let Some(ignored) = found.dated_in_the_future.first()
            && !self.has_warned_about_the_future.swap(true, Ordering::Relaxed)
        {
            let message = format!(
                "{} is dated later than the clock; it is ignored (not counted, not deleted). \
                 Remove it when it is not needed",
                ignored.display()
            );
            self.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
        }

        let newest = found.newest_first.first().map(|copy| copy.made_at);
        if let Some(newest) = newest {
            self.note_success(newest);
        }

        newest
    }

    fn sweep_interrupted(&self) {
        for leftover in self.folder.interrupted() {
            match std::fs::remove_dir_all(&leftover) {
                Ok(()) => {
                    self.inform(&format!("removed the leftover of an interrupted backup: {}", leftover.display()));
                }
                Err(error) => {
                    let message =
                        format!("could not remove the leftover of an interrupted backup {}", leftover.display());
                    self.log.write(LogLevel::Warning, LOG_SOURCE, &message, Some(&error));
                }
            }
        }
    }

    fn prune(&self) {
        for old in self.folder.copies(self.clock.now()).newest_first.iter().skip(self.copies_kept) {
            if let Err(error) = std::fs::remove_dir_all(&old.path) {
                let message = format!("could not remove old backup {}", old.path.display());
                self.log.write(LogLevel::Warning, LOG_SOURCE, &message, Some(&error));
            }
        }
    }

    fn note_success(&self, at: OffsetDateTime) {
        let mut last_success = self.last_success_slot();
        *last_success = (*last_success).max(Some(at));
    }

    fn last_success_slot(&self) -> MutexGuard<'_, Option<OffsetDateTime>> {
        self.last_success.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn inform(&self, message: &str) {
        self.log.write(LogLevel::Information, LOG_SOURCE, message, None);
    }
}
