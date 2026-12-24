use super::{kind_of, sql_state};
use crate::error::{StorageError, StorageErrorKind};

#[test]
fn a_sql_state_becomes_the_kind_its_caller_acts_on() {
    for (state, kind) in [
        ("40001", StorageErrorKind::Retryable),
        ("40P01", StorageErrorKind::Retryable),
        ("57014", StorageErrorKind::QueryTimeout),
        ("53100", StorageErrorKind::Full),
        ("08006", StorageErrorKind::Unavailable),
        ("25006", StorageErrorKind::Unavailable),
        ("53300", StorageErrorKind::Unavailable),
        ("57P01", StorageErrorKind::Unavailable),
        ("57P03", StorageErrorKind::Unavailable),
        ("58030", StorageErrorKind::Unavailable),
        ("23505", StorageErrorKind::Conflict(None)),
        ("23503", StorageErrorKind::Conflict(None)),
        ("23514", StorageErrorKind::Conflict(None)),
        ("42501", StorageErrorKind::Failed),
        ("42P01", StorageErrorKind::Failed),
        ("22021", StorageErrorKind::Failed),
    ] {
        assert_eq!(kind_of(state, "the message"), kind, "{state}");
    }
}

#[test]
fn a_row_without_a_partition_is_not_a_conflict() {
    let message = "no partition of relation \"message_event\" found for row";
    assert_eq!(kind_of("23514", message), StorageErrorKind::MissingPartition);
}

#[test]
fn an_error_that_is_not_from_the_server_has_no_sql_state() {
    let error = StorageError::unavailable("outer").caused_by(StorageError::unavailable("inner"));
    assert_eq!(sql_state(&error), None);
}
