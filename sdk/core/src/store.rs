use rusqlite::types::Value as Cell;
use rusqlite::{Connection, OptionalExtension as _, Row, params, params_from_iter};

use crate::changes::{Change, ChangeKind};
use crate::error::Result;
use crate::exchange::{ChangedMessage, Problem, Removal};
use crate::folding::{folded, like_pattern};
use crate::model::{
    Conversation, ConversationPage, Folder, FolderRole, ListFilter, Mailbox, Message, MessageSummary, Person,
};
use crate::outgoing::{Composition, Outgoing, OutgoingState};
use crate::schema;

const KEPT_BODIES: i64 = 1_000;
const MOST_PARTICIPANTS: usize = 5;
const SUMMARY: &str = "json, folder_id, is_seen, is_flagged, keywords";
const REACH: &str = "(o.is_complete = 1 OR m.received_at >= o.oldest_at)";

pub struct Store {
    connection: Connection,
}

pub(crate) struct WaitingChange {
    pub id: i64,
    pub change: Change,
    pub attempts: i64,
}

pub(crate) struct WaitingOutgoing {
    pub outgoing: Outgoing,
    pub version: i64,
    pub draft_id: Option<String>,
    pub attempts: i64,
}

impl Store {
    pub fn open(path: &str) -> Result<Self> {
        Ok(Self { connection: schema::open(path)? })
    }

    pub(crate) fn begin(&self) -> Result<()> {
        Ok(self.connection.execute_batch("BEGIN IMMEDIATE")?)
    }

    pub(crate) fn commit(&self) -> Result<()> {
        Ok(self.connection.execute_batch("COMMIT")?)
    }

    pub(crate) fn roll_back(&self) {
        let _ = self.connection.execute_batch("ROLLBACK");
    }

    pub fn forget_everything(&self) -> Result<()> {
        self.connection.execute_batch(
            "BEGIN IMMEDIATE; DELETE FROM mailbox; DELETE FROM folder; DELETE FROM message; DELETE FROM body; \
             DELETE FROM opened_folder; DELETE FROM waiting_change; DELETE FROM outgoing; DELETE FROM resource; COMMIT; \
             VACUUM; PRAGMA wal_checkpoint(TRUNCATE);",
        )?;
        Ok(())
    }

    pub fn mailboxes(&self) -> Result<Vec<Mailbox>> {
        self.read_all("SELECT json FROM mailbox ORDER BY position", &[])
    }

    pub(crate) fn set_mailboxes(&self, mailboxes: &[Mailbox]) -> Result<()> {
        let known: Vec<String> = self.mailboxes()?.into_iter().map(|mailbox| mailbox.id).collect();
        for gone in known.iter().filter(|id| mailboxes.iter().all(|mailbox| mailbox.id != **id)) {
            for table in ["folder", "message", "body", "opened_folder", "waiting_change", "outgoing"] {
                self.connection.execute(&format!("DELETE FROM {table} WHERE mailbox_id = ?1"), [gone])?;
            }

            self.connection.execute("DELETE FROM mailbox WHERE id = ?1", [gone])?;
        }

        for (position, mailbox) in (0_i64..).zip(mailboxes) {
            self.connection.execute(
                "INSERT INTO mailbox (id, position, since, json) VALUES (?1, ?2, NULL, ?3) \
                 ON CONFLICT (id) DO UPDATE SET position = excluded.position, json = excluded.json",
                params![mailbox.id, position, serde_json::to_string(mailbox)?],
            )?;
        }

        Ok(())
    }

    pub(crate) fn since(&self, mailbox_id: &str) -> Result<Option<i64>> {
        let sql = "SELECT since FROM mailbox WHERE id = ?1";
        Ok(self.connection.query_row(sql, [mailbox_id], |row| row.get(0)).optional()?.flatten())
    }

    pub(crate) fn set_since(&self, mailbox_id: &str, since: i64) -> Result<()> {
        self.connection.execute("UPDATE mailbox SET since = ?2 WHERE id = ?1", params![mailbox_id, since])?;
        Ok(())
    }

    pub fn folders(&self, mailbox_id: &str) -> Result<Vec<Folder>> {
        let mut folders: Vec<Folder> =
            self.read_all("SELECT json FROM folder WHERE mailbox_id = ?1 ORDER BY position", &[&mailbox_id])?;
        for folder in &mut folders {
            let sql = "SELECT COALESCE(SUM(folder_id = ?2 AND is_hidden = 0 AND is_seen = 0), 0) \
                - COALESCE(SUM(server_folder_id = ?2 AND server_is_seen = 0), 0) \
                FROM message WHERE mailbox_id = ?1 AND (folder_id = ?2 OR server_folder_id = ?2)";
            let waiting: i64 = self.connection.query_row(sql, params![mailbox_id, folder.id], |row| row.get(0))?;
            folder.unseen_count = (folder.unseen_count + waiting).max(0);
        }

        Ok(folders)
    }

    pub(crate) fn set_folders(&self, mailbox_id: &str, folders: &[Folder]) -> Result<()> {
        self.connection.execute("DELETE FROM folder WHERE mailbox_id = ?1", [mailbox_id])?;
        for (position, folder) in (0_i64..).zip(folders) {
            let role = folder.role.map(|role| serde_json::to_string(&role)).transpose()?;
            self.connection.execute(
                "INSERT INTO folder (mailbox_id, id, position, role, json) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![mailbox_id, folder.id, position, role, serde_json::to_string(folder)?],
            )?;
        }

        Ok(())
    }

    pub(crate) fn folder_with_role(&self, mailbox_id: &str, role: FolderRole) -> Result<Option<String>> {
        let sql = "SELECT id FROM folder WHERE mailbox_id = ?1 AND role = ?2";
        let parameters = params![mailbox_id, serde_json::to_string(&role)?];
        Ok(self.connection.query_row(sql, parameters, |row| row.get(0)).optional()?)
    }

    pub(crate) fn opened_folders(&self, mailbox_id: &str) -> Result<Vec<String>> {
        let mut statement =
            self.connection.prepare_cached("SELECT folder_id FROM opened_folder WHERE mailbox_id = ?1")?;
        let ids = statement.query_map([mailbox_id], |row| row.get(0))?;
        Ok(ids.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn next_page(&self, mailbox_id: &str, folder_id: &str) -> Result<Option<Option<String>>> {
        let sql = "SELECT next_cursor, is_complete FROM opened_folder WHERE mailbox_id = ?1 AND folder_id = ?2";
        let read = |row: &Row<'_>| Ok((row.get::<_, Option<String>>(0)?, row.get::<_, bool>(1)?));
        let opened = self.connection.query_row(sql, [mailbox_id, folder_id], read).optional()?;
        Ok(match opened {
            None => Some(None),
            Some((_, true)) => None,
            Some((cursor, false)) => Some(cursor),
        })
    }

    pub(crate) fn extend_folder(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        messages: &[MessageSummary],
        next_cursor: Option<&str>,
    ) -> Result<()> {
        for message in messages {
            self.set_message(mailbox_id, message)?;
        }

        let oldest_at = messages.iter().map(|message| message.received_at.as_str()).min().unwrap_or_default();
        self.connection.execute(
            "INSERT INTO opened_folder (mailbox_id, folder_id, oldest_at, next_cursor, is_complete) \
             VALUES (?1, ?2, ?3, ?4, ?5) ON CONFLICT (mailbox_id, folder_id) DO UPDATE SET \
             oldest_at = MIN(oldest_at, excluded.oldest_at), next_cursor = excluded.next_cursor, \
             is_complete = excluded.is_complete",
            params![mailbox_id, folder_id, oldest_at, next_cursor, next_cursor.is_none()],
        )?;
        Ok(())
    }

    pub(crate) fn start_over(&self, mailbox_id: &str) -> Result<()> {
        self.connection.execute("DELETE FROM message WHERE mailbox_id = ?1", [mailbox_id])?;
        self.connection.execute("DELETE FROM opened_folder WHERE mailbox_id = ?1", [mailbox_id])?;
        Ok(())
    }

    pub(crate) fn follow(&self, mailbox_id: &str, messages: &[MessageSummary], removals: &[Removal]) -> Result<()> {
        for removal in removals {
            let sql = "DELETE FROM message WHERE mailbox_id = ?1 AND id = ?2 AND change_sequence <= ?3 \
                AND (?4 = 0 OR server_folder_id = ?5)";
            let parameters =
                params![mailbox_id, removal.message_id, removal.change_sequence, removal.was_moved, removal.folder_id];
            let is_gone = self.connection.execute(sql, parameters)? > 0;
            if is_gone && !removal.was_moved {
                self.forget_body(mailbox_id, &removal.message_id)?;
            }
        }

        for message in messages {
            if self.is_in_reach(mailbox_id, message)? {
                self.set_message(mailbox_id, message)?;
            }
        }

        Ok(())
    }

    fn is_in_reach(&self, mailbox_id: &str, message: &MessageSummary) -> Result<bool> {
        let sql = "SELECT EXISTS (SELECT 1 FROM message WHERE mailbox_id = ?1 AND id = ?2) \
            OR EXISTS (SELECT 1 FROM message WHERE mailbox_id = ?1 AND thread_id = ?3) \
            OR EXISTS (SELECT 1 FROM opened_folder WHERE mailbox_id = ?1 AND folder_id = ?4 \
                AND (is_complete = 1 OR oldest_at <= ?5))";
        let parameters = params![mailbox_id, message.id, message.thread_id, message.folder_id, message.received_at];
        Ok(self.connection.query_row(sql, parameters, |row| row.get(0))?)
    }

    pub(crate) fn set_message(&self, mailbox_id: &str, message: &MessageSummary) -> Result<()> {
        let people = message.from.iter().chain(&message.recipients);
        let people: Vec<String> =
            people.map(|person| format!("{} {}", person.name.as_deref().unwrap_or_default(), person.address)).collect();
        let words = folded(&format!(
            "{} {} {}",
            message.subject.as_deref().unwrap_or_default(),
            people.join(" "),
            message.snippet
        ));
        let changed = self.connection.execute(
            "INSERT INTO message (mailbox_id, id, thread_id, folder_id, server_folder_id, received_at, is_seen, \
             server_is_seen, is_flagged, is_hidden, is_draft, has_attachment, keywords, change_sequence, words, json) \
             VALUES (?1, ?2, ?3, ?4, ?4, ?5, ?6, ?6, ?7, 0, ?8, ?9, ?10, ?11, ?12, ?13) \
             ON CONFLICT (mailbox_id, id) DO UPDATE SET thread_id = excluded.thread_id, folder_id = excluded.folder_id, \
             server_folder_id = excluded.server_folder_id, received_at = excluded.received_at, \
             is_seen = excluded.is_seen, server_is_seen = excluded.server_is_seen, is_flagged = excluded.is_flagged, \
             is_hidden = 0, is_draft = excluded.is_draft, has_attachment = excluded.has_attachment, \
             keywords = excluded.keywords, change_sequence = excluded.change_sequence, words = excluded.words, \
             json = excluded.json WHERE excluded.change_sequence >= message.change_sequence",
            params![
                mailbox_id,
                message.id,
                message.thread_id,
                message.folder_id,
                message.received_at,
                message.is_seen,
                message.is_flagged,
                message.is_draft,
                message.attachment_count > 0,
                serde_json::to_string(&message.keywords)?,
                message.change_sequence,
                words,
                serde_json::to_string(message)?
            ],
        )?;
        if changed > 0 { self.apply_waiting(mailbox_id, &message.id) } else { Ok(()) }
    }

    fn apply_waiting(&self, mailbox_id: &str, message_id: &str) -> Result<()> {
        for waiting in self.waiting_changes(mailbox_id)? {
            if waiting.change.message_ids.iter().any(|id| id == message_id) {
                self.apply(mailbox_id, message_id, &waiting.change)?;
            }
        }

        Ok(())
    }

    fn apply(&self, mailbox_id: &str, message_id: &str, change: &Change) -> Result<()> {
        if change.kind() != ChangeKind::Update {
            let sql = "UPDATE message SET is_hidden = 1 WHERE mailbox_id = ?1 AND id = ?2";
            self.connection.execute(sql, [mailbox_id, message_id])?;
            return Ok(());
        }

        let sql = "SELECT keywords FROM message WHERE mailbox_id = ?1 AND id = ?2";
        let before: Option<String> =
            self.connection.query_row(sql, [mailbox_id, message_id], |row| row.get(0)).optional()?;
        let Some(before) = before else {
            return Ok(());
        };
        let keywords = change.keywords_after(&serde_json::from_str::<Vec<String>>(&before)?);
        self.connection.execute(
            "UPDATE message SET is_seen = COALESCE(?3, is_seen), is_flagged = COALESCE(?4, is_flagged), \
             folder_id = COALESCE(?5, folder_id), keywords = ?6 WHERE mailbox_id = ?1 AND id = ?2",
            params![
                mailbox_id,
                message_id,
                change.is_seen,
                change.is_flagged,
                change.move_to,
                serde_json::to_string(&keywords)?
            ],
        )?;
        Ok(())
    }

    fn restore(&self, mailbox_id: &str, message_ids: &[String]) -> Result<()> {
        for id in message_ids {
            let sql = "SELECT json FROM message WHERE mailbox_id = ?1 AND id = ?2";
            let json: Option<String> = self.connection.query_row(sql, [mailbox_id, id], |row| row.get(0)).optional()?;
            if let Some(json) = json {
                self.set_message(mailbox_id, &serde_json::from_str(&json)?)?;
            }
        }

        Ok(())
    }

    pub(crate) fn add_change(&self, mailbox_id: &str, change: &Change, not_before: i64) -> Result<i64> {
        self.connection.execute(
            "INSERT INTO waiting_change (mailbox_id, not_before, attempts, json) VALUES (?1, ?2, 0, ?3)",
            params![mailbox_id, not_before, serde_json::to_string(change)?],
        )?;
        let id = self.connection.last_insert_rowid();
        for message_id in &change.message_ids {
            self.apply(mailbox_id, message_id, change)?;
        }

        Ok(id)
    }

    fn waiting_changes(&self, mailbox_id: &str) -> Result<Vec<WaitingChange>> {
        let sql = "SELECT id, attempts, json FROM waiting_change WHERE mailbox_id = ?1 ORDER BY id";
        let mut statement = self.connection.prepare_cached(sql)?;
        let rows = statement.query_map([mailbox_id], |row| Ok((row.get(0)?, row.get(1)?, row.get::<_, String>(2)?)))?;
        let mut waiting = Vec::new();
        for row in rows {
            let (id, attempts, json) = row?;
            waiting.push(WaitingChange { id, attempts, change: serde_json::from_str(&json)? });
        }

        Ok(waiting)
    }

    pub(crate) fn first_change(&self, mailbox_id: &str, now_ms: i64) -> Result<Option<i64>> {
        let sql = "SELECT id, not_before FROM waiting_change WHERE mailbox_id = ?1 ORDER BY id LIMIT 1";
        let read = |row: &Row<'_>| Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?));
        let first = self.connection.query_row(sql, [mailbox_id], read).optional()?;
        Ok(first.filter(|(_, not_before)| *not_before <= now_ms).map(|(id, _)| id))
    }

    pub(crate) fn change(&self, id: i64) -> Result<Option<WaitingChange>> {
        let sql = "SELECT attempts, json FROM waiting_change WHERE id = ?1";
        let read = |row: &Row<'_>| Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?));
        let found = self.connection.query_row(sql, [id], read).optional()?;
        found
            .map(|(attempts, json)| Ok(WaitingChange { id, attempts, change: serde_json::from_str(&json)? }))
            .transpose()
    }

    pub(crate) fn put_off_change(&self, id: i64, not_before: i64) -> Result<()> {
        let sql = "UPDATE waiting_change SET attempts = attempts + 1, not_before = ?2 WHERE id = ?1";
        self.connection.execute(sql, params![id, not_before])?;
        Ok(())
    }

    pub(crate) fn drop_change(&self, mailbox_id: &str, id: i64) -> Result<bool> {
        let Some(waiting) = self.change(id)? else {
            return Ok(false);
        };
        self.connection.execute("DELETE FROM waiting_change WHERE id = ?1", [id])?;
        self.restore(mailbox_id, &waiting.change.message_ids)?;
        Ok(true)
    }

    pub(crate) fn finish_change(&self, mailbox_id: &str, id: i64, changed: &[ChangedMessage]) -> Result<()> {
        let Some(waiting) = self.change(id)? else {
            return Ok(());
        };
        self.connection.execute("DELETE FROM waiting_change WHERE id = ?1", [id])?;
        let snoozed = self.folder_with_role(mailbox_id, FolderRole::Snoozed)?;
        for message_id in &waiting.change.message_ids {
            let Some(mut message) = self.server_message(mailbox_id, message_id)? else {
                continue;
            };
            let answer = changed.iter().find(|changed| changed.id == *message_id);
            match (waiting.change.kind(), answer) {
                (ChangeKind::Update, Some(answer)) => {
                    message.folder_id.clone_from(&answer.folder_id);
                    message.is_seen = answer.is_seen;
                    message.is_flagged = answer.is_flagged;
                    message.keywords.clone_from(&answer.keywords);
                    message.change_sequence = message.change_sequence.max(answer.change_sequence);
                    self.set_message(mailbox_id, &message)?;
                }
                (ChangeKind::Snooze, _) if snoozed.is_some() => {
                    message.folder_id = snoozed.clone().unwrap_or_default();
                    self.set_message(mailbox_id, &message)?;
                }
                _ => self.forget_message(mailbox_id, message_id)?,
            }
        }

        Ok(())
    }

    fn server_message(&self, mailbox_id: &str, id: &str) -> Result<Option<MessageSummary>> {
        let sql = "SELECT json FROM message WHERE mailbox_id = ?1 AND id = ?2";
        let json: Option<String> = self.connection.query_row(sql, [mailbox_id, id], |row| row.get(0)).optional()?;
        Ok(json.map(|json| serde_json::from_str(&json)).transpose()?)
    }

    pub(crate) fn forget_message(&self, mailbox_id: &str, id: &str) -> Result<()> {
        self.connection.execute("DELETE FROM message WHERE mailbox_id = ?1 AND id = ?2", [mailbox_id, id])?;
        self.forget_body(mailbox_id, id)
    }

    fn forget_body(&self, mailbox_id: &str, id: &str) -> Result<()> {
        self.connection.execute("DELETE FROM body WHERE mailbox_id = ?1 AND message_id = ?2", [mailbox_id, id])?;
        Ok(())
    }

    pub fn conversations(
        &self,
        mailbox_id: &str,
        folder_id: &str,
        filter: ListFilter,
        limit: u32,
    ) -> Result<ConversationPage> {
        let wanted = match filter {
            ListFilter::All => "1",
            ListFilter::Unread => "SUM(m.is_seen = 0) > 0",
            ListFilter::Flagged => "MAX(m.is_flagged) = 1",
            ListFilter::Attachments => "MAX(m.has_attachment) = 1",
        };
        let sql = format!(
            "SELECT m.thread_id, MAX(m.received_at), COUNT(*), SUM(m.is_seen = 0), MAX(m.is_flagged), MAX(m.is_draft), \
             MAX(m.has_attachment) FROM message m JOIN opened_folder o ON o.mailbox_id = m.mailbox_id \
             AND o.folder_id = m.folder_id WHERE m.mailbox_id = ?1 AND m.folder_id = ?2 AND m.is_hidden = 0 AND {REACH} \
             GROUP BY m.thread_id HAVING {wanted} ORDER BY 2 DESC, 1 LIMIT ?3"
        );
        let mut statement = self.connection.prepare_cached(&sql)?;
        let rows = statement.query_map(params![mailbox_id, folder_id, i64::from(limit) + 1], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, bool>(4)?,
                row.get::<_, bool>(5)?,
                row.get::<_, bool>(6)?,
            ))
        })?;
        let mut rows = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        let has_more_here = rows.len() > limit as usize;
        rows.truncate(limit as usize);
        let mut conversations = Vec::with_capacity(rows.len());
        for (id, message_count, unseen_count, is_flagged, has_draft, has_attachment) in rows {
            let messages = self.messages_of(mailbox_id, &id, Some(folder_id))?;
            let Some(latest) = messages.last().cloned() else {
                continue;
            };
            conversations.push(Conversation {
                id,
                mailbox_id: mailbox_id.to_owned(),
                folder_id: folder_id.to_owned(),
                message_count,
                unseen_count,
                is_flagged,
                has_draft,
                has_attachment,
                participants: participants_of(&messages),
                latest,
            });
        }

        let next_page = self.next_page(mailbox_id, folder_id)?;
        Ok(ConversationPage {
            conversations,
            has_more: has_more_here || next_page.is_some(),
            is_loaded: !matches!(next_page, Some(None)),
        })
    }

    pub fn messages_of(
        &self,
        mailbox_id: &str,
        thread_id: &str,
        folder_id: Option<&str>,
    ) -> Result<Vec<MessageSummary>> {
        let discarded = [FolderRole::Trash, FolderRole::Spam];
        let mut left_out = Vec::new();
        for role in discarded {
            left_out.extend(self.folder_with_role(mailbox_id, role)?.filter(|id| Some(id.as_str()) != folder_id));
        }

        let messages = self.summaries(
            &format!(
                "SELECT {SUMMARY} FROM message WHERE mailbox_id = ?1 AND thread_id = ?2 AND is_hidden = 0 \
                 ORDER BY received_at, id"
            ),
            [Cell::from(mailbox_id.to_owned()), Cell::from(thread_id.to_owned())],
        )?;
        Ok(messages.into_iter().filter(|message| !left_out.contains(&message.folder_id)).collect())
    }

    pub fn find(&self, mailbox_id: &str, text: &str, limit: u32) -> Result<Vec<MessageSummary>> {
        let words: Vec<String> = text.split_whitespace().map(like_pattern).collect();
        if words.is_empty() {
            return Ok(Vec::new());
        }

        let conditions: String =
            (3..).zip(&words).map(|(number, _)| format!(" AND words LIKE ?{number} ESCAPE '\\'")).collect();
        let sql = format!(
            "SELECT {SUMMARY} FROM message WHERE mailbox_id = ?1 AND is_hidden = 0{conditions} \
             ORDER BY received_at DESC, id LIMIT ?2"
        );
        let mut cells = vec![Cell::from(mailbox_id.to_owned()), Cell::from(i64::from(limit))];
        cells.extend(words.into_iter().map(Cell::from));
        self.summaries(&sql, cells)
    }

    fn summaries(&self, sql: &str, cells: impl IntoIterator<Item = Cell>) -> Result<Vec<MessageSummary>> {
        let mut statement = self.connection.prepare_cached(sql)?;
        let rows = statement.query_map(params_from_iter(cells), |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        let mut summaries = Vec::new();
        for row in rows {
            let (json, folder_id, is_seen, is_flagged, keywords) = row?;
            let summary: MessageSummary = serde_json::from_str(&json)?;
            let keywords = serde_json::from_str(&keywords)?;
            summaries.push(MessageSummary { folder_id, is_seen, is_flagged, keywords, ..summary });
        }

        Ok(summaries)
    }

    pub(crate) fn message(&self, mailbox_id: &str, id: &str, now_ms: i64) -> Result<Option<Message>> {
        let sql = "UPDATE body SET used_at = ?3 WHERE mailbox_id = ?1 AND message_id = ?2 RETURNING json";
        let json: Option<String> =
            self.connection.query_row(sql, params![mailbox_id, id, now_ms], |row| row.get(0)).optional()?;
        let Some(json) = json else {
            return Ok(None);
        };
        let message: Message = serde_json::from_str(&json)?;
        let known = self.summaries(
            &format!("SELECT {SUMMARY} FROM message WHERE mailbox_id = ?1 AND id = ?2"),
            [Cell::from(mailbox_id.to_owned()), Cell::from(id.to_owned())],
        )?;
        let summary = known.into_iter().next().unwrap_or_else(|| message.summary.clone());
        Ok(Some(Message { summary, ..message }))
    }

    pub(crate) fn set_body(&self, mailbox_id: &str, message: &Message, now_ms: i64) -> Result<()> {
        self.connection.execute(
            "INSERT INTO body (mailbox_id, message_id, used_at, json) VALUES (?1, ?2, ?3, ?4) \
             ON CONFLICT (mailbox_id, message_id) DO UPDATE SET used_at = excluded.used_at, json = excluded.json",
            params![mailbox_id, message.summary.id, now_ms, serde_json::to_string(message)?],
        )?;
        self.connection.execute(
            "DELETE FROM body WHERE used_at < (SELECT used_at FROM body ORDER BY used_at DESC LIMIT 1 OFFSET ?1)",
            [KEPT_BODIES],
        )?;
        Ok(())
    }

    pub(crate) fn set_outgoing(
        &self,
        id: &str,
        mailbox_id: &str,
        composition: &Composition,
        state: OutgoingState,
        not_before: i64,
    ) -> Result<()> {
        self.connection.execute(
            "INSERT INTO outgoing (id, mailbox_id, state, version, saved_version, draft_id, not_before, attempts, \
             problem_json, json) VALUES (?1, ?2, ?3, 1, 0, NULL, ?4, 0, NULL, ?5) \
             ON CONFLICT (id) DO UPDATE SET state = excluded.state, version = version + 1, \
             not_before = excluded.not_before, attempts = 0, problem_json = NULL, json = excluded.json",
            params![id, mailbox_id, state.to_number(), not_before, serde_json::to_string(composition)?],
        )?;
        Ok(())
    }

    pub(crate) fn adopt_draft(&self, id: &str, draft_id: &str) -> Result<()> {
        let sql = "UPDATE outgoing SET draft_id = ?2, saved_version = version WHERE id = ?1";
        self.connection.execute(sql, [id, draft_id])?;
        Ok(())
    }

    pub fn outgoing(&self, mailbox_id: &str) -> Result<Vec<Outgoing>> {
        let found = self.read_outgoing("WHERE mailbox_id = ?1 ORDER BY not_before, id", &[&mailbox_id])?;
        Ok(found.into_iter().map(|waiting| waiting.outgoing).collect())
    }

    pub(crate) fn outgoing_by_id(&self, id: &str) -> Result<Option<WaitingOutgoing>> {
        Ok(self.read_outgoing("WHERE id = ?1", &[&id])?.pop())
    }

    pub(crate) fn next_outgoing(&self, mailbox_id: &str, now_ms: i64) -> Result<Option<String>> {
        let sql = "SELECT id FROM outgoing WHERE mailbox_id = ?1 AND not_before <= ?2 \
            AND (state = 1 OR (state = 0 AND version > saved_version)) ORDER BY state DESC, not_before, id LIMIT 1";
        Ok(self.connection.query_row(sql, params![mailbox_id, now_ms], |row| row.get(0)).optional()?)
    }

    pub(crate) fn set_upload(&self, id: &str, file: &str, upload_id: &str, now_ms: i64) -> Result<()> {
        let Some(waiting) = self.outgoing_by_id(id)? else {
            return Ok(());
        };
        let mut composition = waiting.outgoing.composition;
        for attachment in composition.attachments.iter_mut().filter(|each| each.file.as_deref() == Some(file)) {
            attachment.upload_id = Some(upload_id.to_owned());
            attachment.uploaded_at_ms = now_ms;
        }

        let sql = "UPDATE outgoing SET json = ?2 WHERE id = ?1";
        self.connection.execute(sql, params![id, serde_json::to_string(&composition)?])?;
        Ok(())
    }

    pub(crate) fn finish_saving(&self, id: &str, version: i64, draft_id: &str) -> Result<()> {
        let sql = "UPDATE outgoing SET draft_id = ?2, saved_version = ?3, attempts = 0 WHERE id = ?1";
        self.connection.execute(sql, params![id, draft_id, version])?;
        Ok(())
    }

    pub(crate) fn put_off_outgoing(&self, id: &str, not_before: i64) -> Result<()> {
        let sql = "UPDATE outgoing SET attempts = attempts + 1, not_before = ?2 WHERE id = ?1";
        self.connection.execute(sql, params![id, not_before])?;
        Ok(())
    }

    pub(crate) fn refuse_outgoing(&self, id: &str, problem: &Problem) -> Result<()> {
        let sql = "UPDATE outgoing SET state = 2, problem_json = ?2 WHERE id = ?1";
        self.connection.execute(sql, params![id, serde_json::to_string(problem)?])?;
        Ok(())
    }

    pub(crate) fn forget_outgoing(&self, id: &str) -> Result<()> {
        self.connection.execute("DELETE FROM outgoing WHERE id = ?1", [id])?;
        Ok(())
    }

    fn read_outgoing(&self, rest: &str, parameters: &[&dyn rusqlite::ToSql]) -> Result<Vec<WaitingOutgoing>> {
        let sql = format!(
            "SELECT id, mailbox_id, state, version, draft_id, not_before, attempts, problem_json, json FROM outgoing {rest}"
        );
        let mut statement = self.connection.prepare_cached(&sql)?;
        let mut rows = statement.query(parameters)?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let problem: Option<String> = row.get(7)?;
            let outgoing = Outgoing {
                id: row.get(0)?,
                mailbox_id: row.get(1)?,
                state: OutgoingState::of_number(row.get(2)?),
                leaves_at_ms: row.get(5)?,
                problem: problem.map(|json| serde_json::from_str(&json)).transpose()?,
                composition: serde_json::from_str(&row.get::<_, String>(8)?)?,
            };
            found.push(WaitingOutgoing {
                outgoing,
                version: row.get(3)?,
                draft_id: row.get(4)?,
                attempts: row.get(6)?,
            });
        }

        Ok(found)
    }

    pub fn resource(&self, path: &str) -> Result<Option<String>> {
        let sql = "SELECT json FROM resource WHERE path = ?1";
        Ok(self.connection.query_row(sql, [path], |row| row.get(0)).optional()?)
    }

    pub(crate) fn set_resource(&self, path: &str, json: &str, now_ms: i64) -> Result<bool> {
        let is_same = self.resource(path)?.as_deref() == Some(json);
        self.connection.execute(
            "INSERT INTO resource (path, loaded_at, json) VALUES (?1, ?2, ?3) \
             ON CONFLICT (path) DO UPDATE SET loaded_at = excluded.loaded_at, json = excluded.json",
            params![path, now_ms, json],
        )?;
        Ok(!is_same)
    }

    pub(crate) fn next_time(&self, now_ms: i64) -> Result<Option<i64>> {
        let sql = "SELECT MIN(at) FROM (SELECT not_before AS at FROM waiting_change UNION ALL \
            SELECT not_before FROM outgoing WHERE state = 1 OR (state = 0 AND version > saved_version)) WHERE at > ?1";
        Ok(self.connection.query_row(sql, [now_ms], |row| row.get(0))?)
    }

    fn read_all<T: serde::de::DeserializeOwned>(
        &self,
        sql: &str,
        parameters: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<T>> {
        let mut statement = self.connection.prepare_cached(sql)?;
        let rows = statement.query_map(parameters, |row| row.get::<_, String>(0))?;
        let mut found = Vec::new();
        for json in rows {
            found.push(serde_json::from_str(&json?)?);
        }

        Ok(found)
    }
}

fn participants_of(messages: &[MessageSummary]) -> Vec<Person> {
    let mut people: Vec<Person> = Vec::new();
    for person in messages.iter().filter_map(|message| message.from.as_ref()) {
        if people.iter().all(|known| known.address != person.address) {
            people.push(person.clone());
        }
    }

    if people.len() > MOST_PARTICIPANTS {
        let latest = people.split_off(people.len() + 1 - MOST_PARTICIPANTS);
        people.truncate(1);
        people.extend(latest);
    }

    people
}
