use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use super::session::SqliteSession;
use crate::engine::Part;
use crate::error::{Result, StorageError};
use crate::options::{SqliteOptions, SqliteSyncMode};
use crate::schema;

const CACHE_KIBIBYTES: u32 = 16 * 1024;
const REPORTED_PROBLEMS: usize = 5;

#[derive(Debug, Clone)]
pub(crate) struct SqliteFile {
    pub(crate) part: Part,
    pub(crate) path: Option<PathBuf>,
    pub(crate) sync: SqliteSyncMode,
    options: SqliteOptions,
}

impl SqliteFile {
    pub(crate) fn new(part: Part, options: &SqliteOptions, sync: SqliteSyncMode, in_memory: bool) -> Self {
        let path = (!in_memory).then(|| options.data_directory.join(file_name(part)));
        Self { part, path, sync, options: options.clone() }
    }

    pub(crate) fn name(&self) -> String {
        file_name(self.part)
    }

    pub(crate) fn is_memory(&self) -> bool {
        self.path.is_none()
    }

    pub(crate) fn open_for_writing(&self) -> Result<SqliteSession> {
        let connection = match &self.path {
            Some(path) => Connection::open_with_flags(path, OpenFlags::default())?,
            None => Connection::open_in_memory()?,
        };
        let mut session = SqliteSession::new(connection);
        if !self.is_memory() {
            if is_empty(&mut session)? {
                session.run_script("PRAGMA auto_vacuum=INCREMENTAL")?;
            }

            session.run_script("PRAGMA journal_mode=WAL")?;
        }

        session.run_script(&format!(
            "PRAGMA synchronous={}; PRAGMA busy_timeout={}; PRAGMA journal_size_limit={}; \
             PRAGMA cache_size=-{CACHE_KIBIBYTES}; PRAGMA foreign_keys=OFF",
            self.sync.name(),
            self.options.busy_timeout.as_millis(),
            self.options.journal_size_limit_bytes,
        ))?;
        if let Some(pages) = self.options.max_page_count {
            session.run_script(&format!("PRAGMA max_page_count={pages}"))?;
        }

        self.ensure_schema(&mut session)?;
        Ok(session)
    }

    pub(crate) fn open_for_reading(&self) -> Result<SqliteSession> {
        let path =
            self.path.as_ref().ok_or_else(|| StorageError::failed("A database in memory has one connection."))?;
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI;
        let mut session = SqliteSession::new(Connection::open_with_flags(path, flags)?);
        session.run_script(&format!(
            "PRAGMA busy_timeout={}; PRAGMA query_only=ON",
            self.options.busy_timeout.as_millis()
        ))?;
        Ok(session)
    }

    pub(crate) fn find_damage(&self, quick: bool) -> Option<String> {
        let path = self.path.as_ref().filter(|path| path.exists())?;
        let problems = check(path, quick).unwrap_or_else(|error| vec![error.to_string()]);
        (!problems.is_empty()).then(|| problems.join("; "))
    }

    pub(crate) fn needs_upgrade(&self) -> Result<bool> {
        if !self.path.as_ref().is_some_and(|path| path.exists()) {
            return Ok(false);
        }

        let version = self.open_for_reading()?.number("PRAGMA user_version")?;
        Ok((1..schema::VERSION).contains(&version))
    }

    pub(crate) fn quarantine(&self, directory: &Path) -> std::io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        fs::create_dir_all(directory)?;
        for suffix in ["", "-wal", "-shm", "-journal"] {
            let source = with_suffix(path, suffix);
            if source.exists() {
                fs::rename(&source, directory.join(format!("{}{suffix}", self.name())))?;
            }
        }

        Ok(())
    }

    pub(crate) fn log_size(&self) -> u64 {
        self.path
            .as_ref()
            .and_then(|path| fs::metadata(with_suffix(path, "-wal")).ok())
            .map_or(0, |metadata| metadata.len())
    }

    fn ensure_schema(&self, session: &mut SqliteSession) -> Result<()> {
        let version = session.number("PRAGMA user_version")?;
        let name = self.name();
        if version > schema::VERSION {
            return Err(StorageError::failed(format!(
                "{name} has schema version {version}, newer than this build supports ({}). Refusing to open it.",
                schema::VERSION
            )));
        }

        if version == schema::VERSION {
            return Ok(());
        }

        if version == 0 && !is_empty(session)? {
            return Err(StorageError::failed(format!(
                "{name} contains tables but no schema version; refusing to modify an unknown database."
            )));
        }

        session.begin()?;
        for (_, script) in schema::sqlite_steps(self.part).iter().filter(|(number, _)| *number > version) {
            session.run_script(script)?;
        }

        session.run_script(&format!("PRAGMA user_version={}", schema::VERSION))?;
        session.commit()
    }
}

fn file_name(part: Part) -> String {
    format!("{}.db", part.name())
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = OsString::from(path);
    name.push(suffix);
    name.into()
}

fn is_empty(session: &mut SqliteSession) -> Result<bool> {
    Ok(session.number("SELECT count(*) FROM sqlite_master WHERE type = 'table'")? == 0)
}

fn check(path: &Path, quick: bool) -> Result<Vec<String>> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let mut session = SqliteSession::new(Connection::open_with_flags(path, flags)?);
    let pragma = if quick { "PRAGMA quick_check" } else { "PRAGMA integrity_check" };
    let mut problems = Vec::new();
    for mut row in session.query(pragma, &[])? {
        let line = row.text()?;
        if !line.eq_ignore_ascii_case("ok") && problems.len() < REPORTED_PROBLEMS {
            problems.push(line);
        }
    }

    Ok(problems)
}

#[cfg(test)]
mod tests;
