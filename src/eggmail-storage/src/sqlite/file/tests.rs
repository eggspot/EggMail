use tempfile::TempDir;

use super::SqliteFile;
use crate::engine::Part;
use crate::error::StorageErrorKind;
use crate::options::{SqliteOptions, SqliteSyncMode};
use crate::schema;
use crate::sqlite::session::SqliteSession;

fn options(directory: &TempDir) -> SqliteOptions {
    SqliteOptions { data_directory: directory.path().to_path_buf(), ..SqliteOptions::default() }
}

fn number(session: &mut SqliteSession, sql: &str) -> i64 {
    session.number(sql).unwrap_or_else(|error| panic!("{sql}: {error}"))
}

#[test]
fn a_writer_uses_the_sync_mode_of_its_file() {
    let directory = TempDir::new().expect("a temporary folder");
    for (sync, expected) in [(SqliteSyncMode::Off, 0), (SqliteSyncMode::Normal, 1), (SqliteSyncMode::Full, 2)] {
        let file = SqliteFile::new(Part::Queue, &options(&directory), sync, false);
        let mut session = file.open_for_writing().expect("the file opens");
        assert_eq!(number(&mut session, "PRAGMA synchronous"), expected, "{sync:?}");
    }
}

#[test]
fn every_file_has_a_write_ahead_log_and_the_configured_limits() {
    let directory = TempDir::new().expect("a temporary folder");
    for part in Part::ALL {
        let file = SqliteFile::new(part, &options(&directory), SqliteSyncMode::Off, false);
        let mut session = file.open_for_writing().expect("the file opens");
        let mode = session.query("PRAGMA journal_mode", &[]).expect("the mode is known")[0].text();
        assert_eq!(mode.expect("the mode is a text"), "wal", "{part:?}");
        for (pragma, expected) in [
            ("auto_vacuum", 2),
            ("busy_timeout", 5000),
            ("journal_size_limit", 64 * 1024 * 1024),
            ("user_version", schema::VERSION),
        ] {
            assert_eq!(number(&mut session, &format!("PRAGMA {pragma}")), expected, "{pragma} of {part:?}");
        }
    }
}

#[test]
fn a_reader_cannot_write() {
    let directory = TempDir::new().expect("a temporary folder");
    let file = SqliteFile::new(Part::Queue, &options(&directory), SqliteSyncMode::Off, false);
    let _writer = file.open_for_writing().expect("the file opens");
    let mut reader = file.open_for_reading().expect("the file opens for reading");
    assert_eq!(number(&mut reader, "SELECT count(*) FROM delivery_queue"), 0);
    let error = reader.execute("DELETE FROM delivery_queue", &[]).expect_err("a reader is read-only");
    assert_eq!(error.kind(), StorageErrorKind::Unavailable);
}

#[test]
fn a_newer_or_an_unknown_database_is_refused() {
    let directory = TempDir::new().expect("a temporary folder");
    for (part, script, reason) in [
        (Part::Queue, "PRAGMA user_version = 99", "newer than this build supports"),
        (Part::Stats, "CREATE TABLE somebody_elses (id INTEGER)", "unknown database"),
    ] {
        let path = directory.path().join(format!("{}.db", part.name()));
        let other = rusqlite::Connection::open(path).expect("the file is created");
        other.execute_batch(script).expect("the file is prepared");
        drop(other);
        let file = SqliteFile::new(part, &options(&directory), SqliteSyncMode::Off, false);
        let error = file.open_for_writing().err().expect("the file is refused");
        assert!(error.to_string().contains(reason), "{error}");
    }
}
