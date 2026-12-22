use std::sync::PoisonError;

use tempfile::TempDir;

use super::{IDLE_READERS, Readers};
use crate::engine::{Part, Row};
use crate::error::{Result, StorageError};
use crate::options::{SqliteOptions, SqliteSyncMode};
use crate::sqlite::file::SqliteFile;
use crate::sqlite::session::SqliteSession;

struct Opened {
    readers: Readers,
    _writer: SqliteSession,
    _directory: TempDir,
}

fn open() -> Opened {
    let directory = TempDir::new().expect("a temporary folder");
    let options = SqliteOptions { data_directory: directory.path().to_path_buf(), ..SqliteOptions::default() };
    let file = SqliteFile::new(Part::Queue, &options, SqliteSyncMode::Off, false);
    let writer = file.open_for_writing().expect("the file opens");
    Opened { readers: Readers::new(file), _writer: writer, _directory: directory }
}

fn idle(readers: &Readers) -> Option<usize> {
    readers.idle.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(Vec::len)
}

fn count(readers: &Readers, in_snapshot: bool) -> Result<Option<i64>> {
    let sql = "SELECT count(*) FROM delivery_queue";
    readers.run(&sql, |session, sql| Box::pin(session.record(sql, &[], Row::int)), in_snapshot)
}

#[test]
fn a_connection_is_used_again() {
    let opened = open();
    for in_snapshot in [false, true, false] {
        assert_eq!(count(&opened.readers, in_snapshot).expect("the queue is readable"), Some(0));
        assert_eq!(idle(&opened.readers), Some(1));
    }
}

#[test]
fn a_connection_that_failed_is_not_used_again() {
    let opened = open();
    count(&opened.readers, false).expect("the queue is readable");
    for in_snapshot in [false, true] {
        let failed: Result<()> =
            opened.readers.run(&(), |_, ()| Box::pin(async { Err(StorageError::failed("no")) }), in_snapshot);
        assert!(failed.is_err());
        assert_eq!(idle(&opened.readers), Some(0));
        count(&opened.readers, false).expect("the queue is readable again");
    }
}

#[test]
fn only_a_few_idle_connections_are_kept() {
    let opened = open();
    let sessions: Vec<_> =
        (0..IDLE_READERS + 6).map(|_| opened.readers.take().expect("a connection opens")).collect();
    for session in sessions {
        opened.readers.give_back(session);
    }

    assert_eq!(idle(&opened.readers), Some(IDLE_READERS));
}

#[test]
fn a_closed_pool_answers_but_keeps_no_connection() {
    let opened = open();
    let in_use = opened.readers.take().expect("a connection opens");
    count(&opened.readers, false).expect("the queue is readable");
    opened.readers.close();
    opened.readers.give_back(in_use);
    assert_eq!(idle(&opened.readers), None);
    assert_eq!(count(&opened.readers, false).expect("the queue is still readable"), Some(0));
    assert_eq!(idle(&opened.readers), None);
}
