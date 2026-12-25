use rusqlite::Connection;

use crate::error::{CoreError, Result};

const VERSION: i64 = 1;
const TABLES: &str = "
CREATE TABLE mailbox (
    id TEXT NOT NULL PRIMARY KEY,
    position INTEGER NOT NULL,
    since INTEGER,
    json TEXT NOT NULL
) STRICT;

CREATE TABLE folder (
    mailbox_id TEXT NOT NULL,
    id TEXT NOT NULL,
    position INTEGER NOT NULL,
    role TEXT,
    json TEXT NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT, WITHOUT ROWID;

CREATE TABLE message (
    mailbox_id TEXT NOT NULL,
    id TEXT NOT NULL,
    thread_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    server_folder_id TEXT NOT NULL,
    received_at TEXT NOT NULL,
    is_seen INTEGER NOT NULL,
    server_is_seen INTEGER NOT NULL,
    is_flagged INTEGER NOT NULL,
    is_hidden INTEGER NOT NULL,
    is_draft INTEGER NOT NULL,
    has_attachment INTEGER NOT NULL,
    keywords TEXT NOT NULL,
    change_sequence INTEGER NOT NULL,
    words TEXT NOT NULL,
    json TEXT NOT NULL,
    PRIMARY KEY (mailbox_id, id)
) STRICT, WITHOUT ROWID;

CREATE INDEX ix_message_folder ON message (mailbox_id, folder_id, received_at);
CREATE INDEX ix_message_thread ON message (mailbox_id, thread_id);

CREATE TABLE body (
    mailbox_id TEXT NOT NULL,
    message_id TEXT NOT NULL,
    used_at INTEGER NOT NULL,
    json TEXT NOT NULL,
    PRIMARY KEY (mailbox_id, message_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX ix_body_used_at ON body (used_at);

CREATE TABLE opened_folder (
    mailbox_id TEXT NOT NULL,
    folder_id TEXT NOT NULL,
    oldest_at TEXT NOT NULL,
    next_cursor TEXT,
    is_complete INTEGER NOT NULL,
    PRIMARY KEY (mailbox_id, folder_id)
) STRICT, WITHOUT ROWID;

CREATE TABLE waiting_change (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    mailbox_id TEXT NOT NULL,
    not_before INTEGER NOT NULL,
    attempts INTEGER NOT NULL,
    json TEXT NOT NULL
) STRICT;

CREATE TABLE outgoing (
    id TEXT NOT NULL PRIMARY KEY,
    mailbox_id TEXT NOT NULL,
    state INTEGER NOT NULL,
    version INTEGER NOT NULL,
    saved_version INTEGER NOT NULL,
    draft_id TEXT,
    not_before INTEGER NOT NULL,
    attempts INTEGER NOT NULL,
    problem_json TEXT,
    json TEXT NOT NULL
) STRICT;

CREATE TABLE resource (
    path TEXT NOT NULL PRIMARY KEY,
    loaded_at INTEGER NOT NULL,
    json TEXT NOT NULL
) STRICT;
";

pub(crate) fn open(path: &str) -> Result<Connection> {
    let mut connection = if path.is_empty() { Connection::open_in_memory()? } else { Connection::open(path)? };
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.pragma_update(None, "secure_delete", true)?;
    let version: i64 = connection.pragma_query_value(None, "user_version", |row| row.get(0))?;
    if version > VERSION {
        return Err(CoreError::MadeByNewerVersion);
    }

    if version == 0 {
        let transaction = connection.transaction()?;
        transaction.execute_batch(TABLES)?;
        transaction.pragma_update(None, "user_version", VERSION)?;
        transaction.commit()?;
    }

    Ok(connection)
}
