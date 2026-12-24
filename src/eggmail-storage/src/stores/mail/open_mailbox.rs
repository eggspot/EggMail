use std::collections::BTreeMap;

use eggmail_core::ids;
use time::OffsetDateTime;
use uuid::Uuid;

use super::{name_key, random_bits};
use crate::engine::{Dialect, Row, Session, Statement, values};
use crate::error::{Result, StorageError};
use crate::instants;
use crate::records::{MailDestination, MailFolder, MailFolderRole};

pub(super) const FOLDER_COLUMNS: &str =
    "id, role, name, uid_validity, uid_next, message_count, unseen_count, subscribed, change_sequence";

const FIND_STATE: &str = "SELECT change_sequence, oldest_change, used_bytes, message_count, \
    last_uid_validity, send_day, send_count, is_on_hold FROM mail_state WHERE mailbox_id = $1";
const INSERT_STATE: &str = "INSERT INTO mail_state (mailbox_id, tenant_id, change_sequence, oldest_change, used_bytes, \
    message_count, last_uid_validity, send_day, send_count) VALUES ($1, $2, 0, 0, 0, 0, 0, 0, 0)";
const CHANGE_STATE: &str = "UPDATE mail_state SET change_sequence = $2, oldest_change = $3, used_bytes = $4, \
    message_count = $5, last_uid_validity = $6, send_day = $7, send_count = $8, is_on_hold = $9 WHERE mailbox_id = $1";
const INSERT_FOLDER: &str = "INSERT INTO mail_folder (mailbox_id, id, role, name, name_key, uid_validity, uid_next, \
    message_count, unseen_count, subscribed, change_sequence, created_at) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12)";
const CHANGE_FOLDER: &str = "UPDATE mail_folder SET name = $3, name_key = $4, uid_next = $5, message_count = $6, \
    unseen_count = $7, subscribed = $8, change_sequence = $9 WHERE mailbox_id = $1 AND id = $2";
const REFRESH_THREAD: &str = "INSERT INTO mail_folder_thread (mailbox_id, folder_id, thread_id, latest_message_id, \
    latest_at, message_count, unseen_count) \
    SELECT latest.mailbox_id, latest.folder_id, latest.thread_id, latest.id, latest.received_at, counted.messages, \
    counted.unseen FROM (SELECT mailbox_id, folder_id, thread_id, id, received_at FROM mail_message \
    WHERE mailbox_id = $1 AND folder_id = $2 AND thread_id = $3 ORDER BY received_at DESC, id DESC LIMIT 1) latest \
    CROSS JOIN (SELECT COUNT(*) AS messages, COUNT(CASE WHEN NOT seen THEN 1 END) AS unseen FROM mail_message \
    WHERE mailbox_id = $1 AND folder_id = $2 AND thread_id = $3) counted WHERE true \
    ON CONFLICT (mailbox_id, folder_id, thread_id) DO UPDATE SET latest_message_id = excluded.latest_message_id, \
    latest_at = excluded.latest_at, message_count = excluded.message_count, unseen_count = excluded.unseen_count";
const DELETE_EMPTY_THREAD: &str = "DELETE FROM mail_folder_thread WHERE mailbox_id = $1 AND folder_id = $2 \
    AND thread_id = $3 AND NOT EXISTS (SELECT 1 FROM mail_message WHERE mailbox_id = $1 AND folder_id = $2 \
    AND thread_id = $3)";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(super) struct MailboxState {
    pub(super) change_sequence: i64,
    pub(super) oldest_change: i64,
    pub(super) used_bytes: i64,
    pub(super) message_count: i64,
    pub(super) last_uid_validity: i64,
    pub(super) send_day: i64,
    pub(super) send_count: i64,
    pub(super) is_on_hold: bool,
}

pub(super) struct OpenMailbox<'s> {
    pub(super) session: &'s mut Session,
    pub(super) id: Uuid,
    pub(super) state: MailboxState,
    pub(super) folders: Vec<MailFolder>,
    stored_state: MailboxState,
    stored_folders: Vec<MailFolder>,
    changed_threads: BTreeMap<(Uuid, Uuid), bool>,
}

impl<'s> OpenMailbox<'s> {
    pub(super) async fn open(session: &'s mut Session, id: Uuid) -> Result<Option<Self>> {
        lock(session, id).await?;
        let Some(state) = session.record(FIND_STATE, &values![id], read_state).await? else {
            return Ok(None);
        };
        let folders = folders_of(session, id).await?;
        Ok(Some(Self::new(session, id, state, folders)))
    }

    pub(super) async fn open_or_create(
        session: &'s mut Session,
        tenant_id: Uuid,
        id: Uuid,
        now: OffsetDateTime,
    ) -> Result<Self> {
        lock(session, id).await?;
        if let Some(state) = session.record(FIND_STATE, &values![id], read_state).await? {
            let folders = folders_of(session, id).await?;
            return Ok(Self::new(session, id, state, folders));
        }

        session.execute(INSERT_STATE, &values![id, tenant_id]).await?;
        let mut mailbox = Self::new(session, id, MailboxState::default(), Vec::new());
        for role in MailFolderRole::STANDARD {
            mailbox.add_folder(role, role.standard_name().to_owned(), now).await?;
        }

        Ok(mailbox)
    }

    fn new(session: &'s mut Session, id: Uuid, state: MailboxState, folders: Vec<MailFolder>) -> Self {
        Self {
            session,
            id,
            stored_state: state.clone(),
            stored_folders: folders.clone(),
            state,
            folders,
            changed_threads: BTreeMap::new(),
        }
    }

    pub(super) fn next_change(&mut self) -> i64 {
        self.state.change_sequence += 1;
        self.state.change_sequence
    }

    pub(super) fn position_of(&self, destination: MailDestination) -> Option<usize> {
        self.folders.iter().position(|folder| match destination {
            MailDestination::Folder(id) => folder.id == id,
            MailDestination::Role(role) => folder.role == role,
        })
    }

    pub(super) fn position_of_folder(&self, id: Uuid) -> Result<usize> {
        self.position_of(MailDestination::Folder(id))
            .ok_or_else(|| StorageError::damaged(format!("Mailbox {} has mail in a missing folder.", self.id)))
    }

    pub(super) async fn add_folder(
        &mut self,
        role: MailFolderRole,
        name: String,
        now: OffsetDateTime,
    ) -> Result<MailFolder> {
        let seconds = instants::to_milliseconds(now).div_euclid(1000);
        self.state.last_uid_validity = seconds.max(self.state.last_uid_validity + 1);
        let folder = MailFolder {
            id: ids::new_id_at(now),
            role,
            name,
            uid_validity: self.state.last_uid_validity,
            uid_next: 1,
            message_count: 0,
            unseen_count: 0,
            is_subscribed: true,
            change_sequence: self.next_change(),
        };
        let parameters = values![
            self.id,
            folder.id,
            folder.role,
            &folder.name,
            name_key(&folder.name),
            folder.uid_validity,
            folder.uid_next,
            folder.message_count,
            folder.unseen_count,
            folder.is_subscribed,
            folder.change_sequence,
            now,
        ];
        self.session.execute(INSERT_FOLDER, &parameters).await?;
        self.stored_folders.push(folder.clone());
        self.folders.push(folder.clone());
        Ok(folder)
    }

    pub(super) fn mark_thread_grown(&mut self, folder_id: Uuid, thread_id: Uuid) {
        self.changed_threads.entry((folder_id, thread_id)).or_insert(false);
    }

    pub(super) fn mark_thread_shrunk(&mut self, folder_id: Uuid, thread_id: Uuid) {
        self.changed_threads.insert((folder_id, thread_id), true);
    }

    pub(super) async fn save(self, is_last: bool) -> Result<()> {
        let mut statements = Vec::new();
        if self.state != self.stored_state {
            let state = &self.state;
            let parameters = values![
                self.id,
                state.change_sequence,
                state.oldest_change,
                state.used_bytes,
                state.message_count,
                state.last_uid_validity,
                state.send_day,
                state.send_count,
                state.is_on_hold,
            ];
            statements.push(Statement::new(CHANGE_STATE, parameters));
        }

        for folder in self.folders.iter().filter(|folder| !self.stored_folders.contains(folder)) {
            let parameters = values![
                self.id,
                folder.id,
                &folder.name,
                name_key(&folder.name),
                folder.uid_next,
                folder.message_count,
                folder.unseen_count,
                folder.is_subscribed,
                folder.change_sequence,
            ];
            statements.push(Statement::new(CHANGE_FOLDER, parameters));
        }

        for ((folder_id, thread_id), may_be_empty) in &self.changed_threads {
            let key = values![self.id, *folder_id, *thread_id];
            if *may_be_empty {
                statements.push(Statement::new(DELETE_EMPTY_THREAD, key.clone()));
            }

            statements.push(Statement::new(REFRESH_THREAD, key));
        }

        if is_last {
            self.session.finish(&statements).await.map(drop)
        } else {
            self.session.execute_all(&statements).await.map(drop)
        }
    }
}

async fn lock(session: &mut Session, id: Uuid) -> Result<()> {
    if session.dialect() == Dialect::Postgres {
        session.execute("SELECT pg_advisory_xact_lock($1)", &values![random_bits(id)]).await?;
    }

    Ok(())
}

pub(super) async fn folders_of(session: &mut Session, mailbox_id: Uuid) -> Result<Vec<MailFolder>> {
    let sql = format!("SELECT {FOLDER_COLUMNS} FROM mail_folder WHERE mailbox_id = $1");
    session.records(&sql, &values![mailbox_id], read_folder).await
}

pub(super) fn read_folder(row: &mut Row) -> Result<MailFolder> {
    Ok(MailFolder {
        id: row.id()?,
        role: row.kind()?,
        name: row.text()?,
        uid_validity: row.int()?,
        uid_next: row.int()?,
        message_count: row.int()?,
        unseen_count: row.int()?,
        is_subscribed: row.flag()?,
        change_sequence: row.int()?,
    })
}

fn read_state(row: &mut Row) -> Result<MailboxState> {
    Ok(MailboxState {
        change_sequence: row.int()?,
        oldest_change: row.int()?,
        used_bytes: row.int()?,
        message_count: row.int()?,
        last_uid_validity: row.int()?,
        send_day: row.int()?,
        send_count: row.int()?,
        is_on_hold: row.flag()?,
    })
}
