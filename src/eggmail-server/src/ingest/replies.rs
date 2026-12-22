use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::StorageErrorKind;

use crate::error::ServerError;

pub const ACCEPTED: Reply = Reply::fixed(250, Some("2.0.0"), "Accepted");
pub const LOCKED_OUT: Reply = Reply::fixed(454, Some("4.7.0"), "Too many failed attempts, try again later");
pub const NO_SUCH_USER: Reply = Reply::fixed(550, Some("5.1.1"), "No such user here");
pub const MESSAGE_TOO_LARGE: Reply = Reply::fixed(552, Some("5.3.4"), "Message size exceeds the limit");
pub const TEMPORARY_PROBLEM: Reply =
    Reply::fixed(451, Some("4.3.0"), "Temporary problem accepting the message, try again later");
pub const STORAGE_FULL: Reply = Reply::fixed(452, Some("4.3.1"), "Insufficient system storage, try again later");

pub fn to_failure(log: &dyn MtaLog, source: &'static str, what_failed: &str, error: &ServerError) -> Reply {
    let is_full = error.storage_error().is_some_and(|error| error.kind() == StorageErrorKind::Full);
    if is_full {
        log.write(LogLevel::Error, source, &format!("{what_failed}: the disk is full"), Some(error));
        return STORAGE_FULL;
    }

    log.write(LogLevel::Error, source, what_failed, Some(error));
    TEMPORARY_PROBLEM
}
