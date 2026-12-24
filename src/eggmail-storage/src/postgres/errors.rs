use std::error::Error;
use std::io;

use deadpool_postgres::PoolError;

use crate::error::{StorageError, StorageErrorKind};

pub(crate) const UNDEFINED_OBJECT: &str = "42704";
pub(crate) const UNDEFINED_TABLE: &str = "42P01";
pub(crate) const INSUFFICIENT_PRIVILEGE: &str = "42501";

const CHECK_VIOLATION: &str = "23514";
const STATEMENT_TIMEOUT: &str = "The query ran past the server's time limit for one statement.";

impl From<tokio_postgres::Error> for StorageError {
    fn from(error: tokio_postgres::Error) -> Self {
        let Some(database_error) = error.as_db_error() else {
            let kind = if error.is_closed() || has_io_cause(&error) {
                StorageErrorKind::Unavailable
            } else {
                StorageErrorKind::Failed
            };
            let message = match kind {
                StorageErrorKind::Unavailable => format!("PostgreSQL is unavailable: {}", deepest_message(&error)),
                _ => format!("A PostgreSQL statement failed: {}", deepest_message(&error)),
            };
            return Self::new(kind, message).caused_by(error);
        };
        let kind = kind_of(database_error.code().code(), database_error.message());
        let text = database_error.message();
        let message = match kind {
            StorageErrorKind::Unavailable => format!("PostgreSQL is unavailable: {text}"),
            StorageErrorKind::Full => format!("The disk holding the PostgreSQL database is full: {text}"),
            StorageErrorKind::QueryTimeout => STATEMENT_TIMEOUT.to_owned(),
            StorageErrorKind::Conflict(_) => format!("A stored row conflicts with this one: {text}"),
            _ => format!("A PostgreSQL statement failed: {text}"),
        };
        Self::new(kind, message).caused_by(error)
    }
}

impl From<PoolError> for StorageError {
    fn from(error: PoolError) -> Self {
        match error {
            PoolError::Backend(error) => {
                let mapped = Self::from(error);
                if mapped.is_unavailable() {
                    return mapped;
                }

                Self::unavailable(format!("PostgreSQL is unavailable: {mapped}")).caused_by(mapped)
            }
            PoolError::Timeout(_) => Self::unavailable("PostgreSQL is unavailable: no connection became free in time."),
            other => Self::unavailable(format!("PostgreSQL is unavailable: {other}")).caused_by(other),
        }
    }
}

pub(crate) fn sql_state(error: &StorageError) -> Option<&str> {
    let mut cause = error.source();
    while let Some(current) = cause {
        if let Some(error) = current.downcast_ref::<tokio_postgres::Error>() {
            return error.code().map(|state| state.code());
        }

        cause = current.source();
    }

    None
}

fn kind_of(state: &str, message: &str) -> StorageErrorKind {
    match state {
        "40001" | "40P01" => StorageErrorKind::Retryable,
        "57014" => StorageErrorKind::QueryTimeout,
        "53100" => StorageErrorKind::Full,
        "25006" | "53300" | "53400" | "57P01" | "57P02" | "57P03" | "58000" | "58030" => StorageErrorKind::Unavailable,
        CHECK_VIOLATION if message.contains("no partition") => StorageErrorKind::MissingPartition,
        _ if state.starts_with("08") => StorageErrorKind::Unavailable,
        _ if state.starts_with("23") => StorageErrorKind::Conflict(None),
        _ => StorageErrorKind::Failed,
    }
}

fn has_io_cause(error: &(dyn Error + 'static)) -> bool {
    error.is::<io::Error>() || error.source().is_some_and(has_io_cause)
}

fn deepest_message(error: &(dyn Error + 'static)) -> String {
    error.source().map_or_else(|| error.to_string(), deepest_message)
}

#[cfg(test)]
mod tests;
