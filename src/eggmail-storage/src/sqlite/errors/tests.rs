use std::error::Error as _;

use rusqlite::ffi;

use crate::error::{StorageError, StorageErrorKind};

const UNIQUE: i32 = ffi::SQLITE_CONSTRAINT | (8 << 8);
const FULL_WITH_DETAIL: i32 = ffi::SQLITE_FULL | (1 << 8);

fn translated(code: i32) -> StorageError {
    rusqlite::Error::SqliteFailure(ffi::Error::new(code), Some("the original message".to_owned())).into()
}

#[test]
fn a_sqlite_failure_becomes_the_kind_its_caller_acts_on() {
    for (code, kind) in [
        (ffi::SQLITE_FULL, StorageErrorKind::Full),
        (FULL_WITH_DETAIL, StorageErrorKind::Full),
        (ffi::SQLITE_CONSTRAINT, StorageErrorKind::Conflict(None)),
        (UNIQUE, StorageErrorKind::Conflict(None)),
        (ffi::SQLITE_BUSY, StorageErrorKind::Unavailable),
        (ffi::SQLITE_LOCKED, StorageErrorKind::Unavailable),
        (ffi::SQLITE_READONLY, StorageErrorKind::Unavailable),
        (ffi::SQLITE_IOERR, StorageErrorKind::Unavailable),
        (ffi::SQLITE_CANTOPEN, StorageErrorKind::Unavailable),
        (ffi::SQLITE_CORRUPT, StorageErrorKind::Damaged),
        (ffi::SQLITE_NOTADB, StorageErrorKind::Damaged),
        (ffi::SQLITE_ERROR, StorageErrorKind::Failed),
    ] {
        let error = translated(code);
        assert_eq!(error.kind(), kind, "{code}");
        let source = error.source().expect("the SQLite error is kept").to_string();
        assert!(source.contains("the original message"), "{source}");
    }
}

#[test]
fn a_full_disk_is_also_an_unavailable_storage() {
    assert!(translated(ffi::SQLITE_FULL).is_unavailable());
    assert!(translated(ffi::SQLITE_IOERR).is_unavailable());
    assert!(!translated(ffi::SQLITE_CONSTRAINT).is_unavailable());
}

#[test]
fn an_error_without_a_sqlite_code_is_a_failure() {
    assert_eq!(StorageError::from(rusqlite::Error::InvalidQuery).kind(), StorageErrorKind::Failed);
}
