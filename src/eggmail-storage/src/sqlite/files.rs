use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use eggmail_core::Clock;
use time::OffsetDateTime;
use time::macros::format_description;

use super::copies::copy_files;
use super::file::SqliteFile;
use super::pressure::{self, SqlitePressure};
use super::readers::Readers;
use super::writer::Writer;
use crate::engine::{Part, Session, Work};
use crate::error::{Result, StorageError};
use crate::metrics;
use crate::options::{QueuePersistence, SqliteOptions, SqliteSyncMode, StorageOptions};
use crate::schema;

#[derive(Debug, Clone, PartialEq)]
pub struct QuarantinedFile {
    pub file: String,
    pub directory: PathBuf,
    pub problem: String,
    pub at: OffsetDateTime,
}

pub(crate) struct OpenFile {
    pub(crate) file: SqliteFile,
    pub(crate) writer: Writer,
    readers: Arc<Readers>,
}

pub(crate) struct SqliteFiles {
    options: SqliteOptions,
    open: Vec<OpenFile>,
    quarantined: Vec<QuarantinedFile>,
    clock: Arc<dyn Clock>,
}

impl SqliteFiles {
    pub(crate) async fn open(options: &StorageOptions, in_memory: bool, clock: Arc<dyn Clock>) -> Result<Self> {
        let sqlite = options.sqlite.clone();
        let files = planned_files(options, in_memory);
        if !in_memory {
            fs::create_dir_all(&sqlite.data_directory).map_err(|error| {
                StorageError::unavailable(format!(
                    "The data directory {} cannot be created: {error}",
                    sqlite.data_directory.display()
                ))
                .caused_by(error)
            })?;
        }

        let quarantined = quarantine_damaged(&files, &sqlite, clock.now())?;
        if sqlite.copy_before_upgrade {
            copy_before_upgrade(&files, &sqlite, clock.now())?;
        }

        let mut storage = Self { options: sqlite, open: Vec::new(), quarantined, clock };
        for file in files {
            match Writer::start(&file, &storage.options, Arc::clone(&storage.clock)).await {
                Ok(writer) => {
                    let readers = Arc::new(Readers::new(file.clone()));
                    storage.open.push(OpenFile { file, writer, readers });
                }
                Err(error) => {
                    storage.close().await;
                    return Err(error);
                }
            }
        }

        Ok(storage)
    }

    pub(crate) async fn write<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + 'static,
    {
        self.file(part)?.writer.run(input, work, false).await
    }

    pub(crate) async fn run_alone<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + 'static,
    {
        self.file(part)?.writer.run(input, work, true).await
    }

    pub(crate) async fn lookup<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        let open = self.file(part)?;
        if open.file.is_memory() {
            return open.writer.run(input, work, false).await;
        }

        open.readers.run(&input, work)
    }

    pub(crate) async fn read<I, T, F>(&self, part: Part, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        let open = self.file(part)?;
        if open.file.is_memory() {
            return open.writer.run(input, work, false).await;
        }

        let readers = Arc::clone(&open.readers);
        tokio::task::spawn_blocking(move || readers.run(&input, work))
            .await
            .unwrap_or_else(|error| Err(StorageError::failed("A SQLite read stopped unexpectedly.").caused_by(error)))
    }

    pub(crate) fn opened(&self) -> &[OpenFile] {
        &self.open
    }

    pub(crate) fn quarantined(&self) -> &[QuarantinedFile] {
        &self.quarantined
    }

    pub(crate) fn without_sync(&self) -> Vec<String> {
        let on_disk = self.open.iter().filter(|open| !open.file.is_memory());
        on_disk.filter(|open| open.file.sync == SqliteSyncMode::Off).map(|open| open.file.name()).collect()
    }

    pub(crate) fn pressure(&self) -> SqlitePressure {
        let writers = self.open.iter().map(|open| (open.writer.waiting(), open.writer.activity()));
        pressure::measure(writers, &self.options, self.clock.monotonic())
    }

    pub(crate) fn update_gauges(&self) {
        for open in &self.open {
            let name = open.file.name();
            let labels = [name.as_str()];
            metrics::WRITER_QUEUE_DEPTH.set_for(&labels, i64::try_from(open.writer.waiting()).unwrap_or(i64::MAX));
            if !open.file.is_memory() {
                let was_quarantined = self.quarantined.iter().any(|quarantined| quarantined.file == name);
                metrics::LOG_SIZE.set_for(&labels, i64::try_from(open.file.log_size()).unwrap_or(i64::MAX));
                metrics::SYNC_OFF.set_for(&labels, i64::from(open.file.sync == SqliteSyncMode::Off));
                metrics::QUARANTINED.set_for(&labels, i64::from(was_quarantined));
            }
        }
    }

    pub(crate) async fn close(&self) {
        for open in &self.open {
            open.writer.close().await;
            open.readers.close();
        }
    }

    fn file(&self, part: Part) -> Result<&OpenFile> {
        self.open
            .iter()
            .find(|open| open.file.part == part)
            .ok_or_else(|| StorageError::failed(format!("This storage keeps no {} data.", part.name())))
    }
}

fn planned_files(options: &StorageOptions, in_memory: bool) -> Vec<SqliteFile> {
    let sqlite = &options.sqlite;
    let memory_queue = in_memory || sqlite.queue_persistence == QueuePersistence::Memory;
    Part::ALL
        .into_iter()
        .filter(|part| *part != Part::History || options.records_history())
        .map(|part| match part {
            Part::Queue => SqliteFile::new(part, sqlite, sqlite.sync_mode, memory_queue),
            Part::Config => SqliteFile::new(part, sqlite, sqlite.config_sync_mode, in_memory),
            Part::Mail => SqliteFile::new(part, sqlite, SqliteSyncMode::Full, in_memory),
            Part::Stats | Part::History => SqliteFile::new(part, sqlite, sqlite.sync_mode, in_memory),
        })
        .collect()
}

fn quarantine_damaged(
    files: &[SqliteFile],
    options: &SqliteOptions,
    now: OffsetDateTime,
) -> Result<Vec<QuarantinedFile>> {
    let directory = options.data_directory.join("quarantine").join(stamp_of(now)?);
    let mut quarantined = Vec::new();
    for file in files {
        if let Some(problem) = file.find_damage(options.quick_check) {
            file.quarantine(&directory).map_err(|error| {
                let message = format!("{} is damaged and cannot be moved aside: {error}", file.name());
                StorageError::unavailable(message).caused_by(error)
            })?;
            quarantined.push(QuarantinedFile { file: file.name(), directory: directory.clone(), problem, at: now });
        }
    }

    Ok(quarantined)
}

fn copy_before_upgrade(files: &[SqliteFile], options: &SqliteOptions, now: OffsetDateTime) -> Result<()> {
    let mut outdated = Vec::new();
    for file in files {
        if file.needs_upgrade()? {
            outdated.push(file.clone());
        }
    }

    if outdated.is_empty() {
        return Ok(());
    }

    let name = format!("before-schema-{}-{}", schema::VERSION, stamp_of(now)?);
    copy_files(&outdated, &options.data_directory.join("backups").join(name)).map_err(|error| {
        StorageError::unavailable(format!(
            "The databases must be upgraded, and the copy made before that failed: {error} Make room in the data \
             directory, or start once with Sqlite:CopyBeforeUpgrade=false if you have a backup."
        ))
        .caused_by(error)
    })
}

fn stamp_of(now: OffsetDateTime) -> Result<String> {
    now.format(format_description!("[year][month][day]T[hour][minute][second][subsecond digits:3]Z"))
        .map_err(|error| StorageError::failed("The time cannot be written.").caused_by(error))
}
