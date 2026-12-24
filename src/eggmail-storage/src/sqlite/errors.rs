use rusqlite::ErrorCode;

use crate::error::{StorageError, StorageErrorKind};

pub(crate) const FULL: &str = "The disk holding the SQLite files is full (SQLITE_FULL).";

impl From<rusqlite::Error> for StorageError {
    fn from(error: rusqlite::Error) -> Self {
        let (kind, message) = match error.sqlite_error_code() {
            Some(ErrorCode::DiskFull) => (StorageErrorKind::Full, FULL.to_owned()),
            Some(ErrorCode::ConstraintViolation) => {
                (StorageErrorKind::Conflict(None), format!("A stored row conflicts with this one: {error}"))
            }
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked) => {
                (StorageErrorKind::Unavailable, "A SQLite file is locked by another process.".to_owned())
            }
            Some(ErrorCode::DatabaseCorrupt | ErrorCode::NotADatabase) => {
                (StorageErrorKind::Damaged, format!("A SQLite file is damaged: {error}"))
            }
            Some(ErrorCode::SystemIoFailure | ErrorCode::CannotOpen | ErrorCode::ReadOnly) => {
                (StorageErrorKind::Unavailable, format!("A SQLite file cannot be read or written: {error}"))
            }
            _ => (StorageErrorKind::Failed, format!("A SQLite statement failed: {error}")),
        };
        Self::new(kind, message).caused_by(error)
    }
}

#[cfg(test)]
mod tests;
