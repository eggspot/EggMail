use std::collections::HashSet;

use time::OffsetDateTime;
use uuid::Uuid;

use super::folders::sorted;
use super::message_rows::{self, MessageRow, read_flags};
use super::open_mailbox::{FOLDER_COLUMNS, read_folder};
use super::{MAX_BATCH, MAX_PAGE_SIZE, MailStore, check_batch, lookups};
use crate::engine::{Dialect, Row, Session, SqlBuilder, values};
use crate::error::{Result, StorageError};
use crate::records::{
    MailBody, MailChanges, MailContact, MailFolderRole, MailHeaderBlock, MailMessage, MailQuery, MailRemoval,
    MailThread, MailThreadEntry, MailUidEntry, MailUids, MailboxUsage, Page, StoredBody, TenantMailUsage,
};
use crate::rules::search_terms;
use crate::stores::stored::{self, Stored as _};
use crate::{cursors, instants, text};

const MAX_CONTACTS: usize = 50;
const IDS_AT_ONCE: usize = 500;
const MAX_THREAD_ENTRIES: usize = 10_000;

type Position = Option<(OffsetDateTime, Uuid)>;

fn position_of(cursor: Option<&str>) -> Option<Position> {
    match cursor {
        None => Some(None),
        Some(cursor) => cursors::decode_position(cursor)
            .map(|(milliseconds, id)| Some((instants::from_milliseconds(milliseconds), id))),
    }
}

fn cursor_at(at: OffsetDateTime, id: Uuid) -> String {
    cursors::encode_position(instants::to_milliseconds(at), id)
}

impl MailStore {
    pub async fn threads(
        &self,
        mailbox_id: Uuid,
        folder_id: Uuid,
        limit: usize,
        cursor: Option<&str>,
    ) -> Result<Page<MailThread>> {
        let limit = limit.clamp(1, MAX_PAGE_SIZE);
        let Some(position) = position_of(cursor) else {
            return Ok(Page::empty());
        };
        let rows = self
            .read((mailbox_id, folder_id, position, limit), |session, (mailbox_id, folder_id, position, limit)| {
                Box::pin(async move {
                    let mut sql = SqlBuilder::new(format!(
                        "SELECT t.thread_id, t.folder_id, t.latest_at, t.message_count, t.unseen_count, {} \
                         FROM mail_folder_thread t JOIN mail_message m ON m.mailbox_id = t.mailbox_id \
                         AND m.id = t.latest_message_id WHERE t.mailbox_id = ",
                        stored::columns_of::<MessageRow>("m")
                    ));
                    sql.bind(*mailbox_id).and("t.folder_id = ", *folder_id);
                    add_position(&mut sql, "(t.latest_at, t.thread_id)", *position);
                    sql.push(" ORDER BY t.latest_at DESC, t.thread_id DESC LIMIT ").bind(*limit + 1);
                    session.records(sql.sql(), sql.parameters(), read_thread).await
                })
            })
            .await?;
        Ok(Page::of_rows(rows, limit, |thread| cursor_at(thread.latest_at, thread.id)))
    }

    pub async fn thread_messages(&self, mailbox_id: Uuid, thread_id: Uuid) -> Result<Vec<MailMessage>> {
        self.read((mailbox_id, thread_id), |session, (mailbox_id, thread_id)| {
            let rest = "WHERE mailbox_id = $1 AND thread_id = $2 ORDER BY received_at, id LIMIT $3";
            Box::pin(async move {
                let parameters = values![*mailbox_id, *thread_id, MAX_BATCH];
                stored::select(session, rest, &parameters).await.map(messages_of)
            })
        })
        .await
    }

    pub async fn thread_entries(
        &self,
        mailbox_id: Uuid,
        folder_id: Uuid,
        thread_ids: &[Uuid],
    ) -> Result<Vec<MailThreadEntry>> {
        if thread_ids.is_empty() {
            return Ok(Vec::new());
        }

        let input = (mailbox_id, folder_id, thread_ids.to_vec());
        self.read(input, |session, (mailbox_id, folder_id, thread_ids)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(
                    "SELECT thread_id, kind, from_name, from_address, flagged, draft, attachment_count, keywords \
                     FROM mail_message WHERE mailbox_id = ",
                );
                sql.bind(*mailbox_id).push(" AND thread_id IN ").in_list(thread_ids);
                sql.push(" AND (discarded_at IS NULL OR folder_id = ").bind(*folder_id);
                sql.push(") ORDER BY received_at, id LIMIT ").bind(MAX_THREAD_ENTRIES);
                session.records(sql.sql(), sql.parameters(), read_thread_entry).await
            })
        })
        .await
    }

    pub async fn messages_of_threads(
        &self,
        mailbox_id: Uuid,
        folder_id: Uuid,
        thread_ids: &[Uuid],
    ) -> Result<Vec<Uuid>> {
        if thread_ids.is_empty() {
            return Ok(Vec::new());
        }

        let input = (mailbox_id, folder_id, thread_ids.to_vec());
        self.read(input, |session, (mailbox_id, folder_id, thread_ids)| {
            Box::pin(async move {
                let sql = lookups::ids_in_threads(*mailbox_id, *folder_id, thread_ids);
                session.records(sql.sql(), sql.parameters(), Row::id).await
            })
        })
        .await
    }

    pub async fn messages(&self, mailbox_id: Uuid, ids: &[Uuid]) -> Result<Vec<MailMessage>> {
        check_batch(ids)?;
        self.read((mailbox_id, ids.to_vec()), |session, (mailbox_id, ids)| {
            Box::pin(async move { message_rows::load(session, *mailbox_id, ids).await.map(messages_of) })
        })
        .await
    }

    pub async fn message(&self, mailbox_id: Uuid, id: Uuid) -> Result<Option<MailMessage>> {
        self.read((mailbox_id, id), |session, (mailbox_id, id)| {
            Box::pin(async move {
                let rest = "WHERE mailbox_id = $1 AND id = $2";
                let row: Option<MessageRow> = stored::select_one(session, rest, &values![*mailbox_id, *id]).await?;
                Ok(row.map(|row| row.message))
            })
        })
        .await
    }

    pub async fn mailbox_of_sent(&self, outbound_message_id: Uuid) -> Result<Option<Uuid>> {
        self.read(outbound_message_id, |session, outbound_message_id| {
            Box::pin(async move {
                let sql = "SELECT mailbox_id FROM mail_message WHERE outbound_message_id = $1 ORDER BY id LIMIT 1";
                session.record(sql, &values![*outbound_message_id], Row::id).await
            })
        })
        .await
    }

    pub async fn sent_message(&self, mailbox_id: Uuid, outbound_message_id: Uuid) -> Result<Option<MailMessage>> {
        self.read((mailbox_id, outbound_message_id), |session, (mailbox_id, outbound_message_id)| {
            Box::pin(async move {
                let parameters = values![*mailbox_id, *outbound_message_id];
                let row: Option<MessageRow> = stored::select_one(session, lookups::SENT_COPY, &parameters).await?;
                Ok(row.map(|row| row.message))
            })
        })
        .await
    }

    pub async fn body(&self, mailbox_id: Uuid, message_id: Uuid) -> Result<Option<MailBody>> {
        self.read((mailbox_id, message_id), |session, (mailbox_id, message_id)| {
            Box::pin(async move {
                let sql = "SELECT id, raw, object_key, size FROM mail_body WHERE mailbox_id = $1 AND id = \
                    (SELECT body_id FROM mail_message WHERE mailbox_id = $1 AND id = $2)";
                session.record(sql, &values![*mailbox_id, *message_id], read_body).await
            })
        })
        .await
    }

    pub async fn search(&self, mailbox_id: Uuid, query: &MailQuery) -> Result<Page<MailMessage>> {
        let limit = query.limit.clamp(1, MAX_PAGE_SIZE);
        let wanted_text = query.text.as_deref().filter(|text| !text.trim().is_empty());
        let terms = wanted_text.map(search_terms::of_query).unwrap_or_default();
        let matches_nothing = (wanted_text.is_some() && terms.is_empty())
            || query.from.as_deref().is_some_and(|from| !text::is_storable(from));
        let position = position_of(query.cursor.as_deref()).filter(|_| !matches_nothing);
        let Some(position) = position else {
            return Ok(Page::empty());
        };
        let search = Search { mailbox_id, query: query.clone(), terms, position, limit };
        let rows = self.read(search, |session, search| Box::pin(search.run(session))).await?;
        Ok(Page::of_rows(rows, limit, |message| cursor_at(message.received_at, message.id)))
    }

    pub async fn folder_messages(
        &self,
        mailbox_id: Uuid,
        folder_id: Uuid,
        uids: &MailUids,
        changed_since: i64,
        limit: usize,
    ) -> Result<Vec<MailMessage>> {
        check_uids(uids)?;
        let input = (mailbox_id, folder_id, uids.clone(), changed_since, limit.clamp(1, MAX_BATCH));
        self.read(input, |session, (mailbox_id, folder_id, uids, changed_since, limit)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(stored::select_sql::<MessageRow>("WHERE mailbox_id = "));
                sql.bind(*mailbox_id).and("folder_id = ", *folder_id);
                add_uids(&mut sql, "uid", uids);
                add_changed_since(&mut sql, *changed_since);
                sql.push(" ORDER BY uid LIMIT ").bind(*limit);
                session.records(sql.sql(), sql.parameters(), MessageRow::read).await.map(messages_of)
            })
        })
        .await
    }

    pub async fn headers(&self, mailbox_id: Uuid, folder_id: Uuid, uids: &MailUids) -> Result<Vec<MailHeaderBlock>> {
        check_uids(uids)?;
        self.read((mailbox_id, folder_id, uids.clone()), |session, (mailbox_id, folder_id, uids)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(format!(
                    "SELECT m.uid, m.id, COALESCE(b.header, {}) FROM mail_message m JOIN mail_body b \
                     ON b.mailbox_id = m.mailbox_id AND b.id = m.body_id WHERE m.mailbox_id = ",
                    session.dialect().header_block_of("b.raw")
                ));
                sql.bind(*mailbox_id).and("m.folder_id = ", *folder_id);
                add_uids(&mut sql, "m.uid", uids);
                sql.push(" ORDER BY m.uid LIMIT ").bind(MAX_BATCH);
                let read = |row: &mut Row| {
                    let (uid, message_id) = (row.int()?, row.id()?);
                    Ok(MailHeaderBlock { uid, message_id, header: row.opt_bytes()?.map(Into::into) })
                };
                session.records(sql.sql(), sql.parameters(), read).await
            })
        })
        .await
    }

    pub async fn uids_with_text(&self, mailbox_id: Uuid, folder_id: Uuid, text: &str) -> Result<Vec<i64>> {
        let terms = search_terms::of_query(text);
        if terms.is_empty() {
            return Ok(Vec::new());
        }

        self.read((mailbox_id, folder_id, terms), |session, (mailbox_id, folder_id, terms)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new("SELECT uid FROM mail_message WHERE mailbox_id = ");
                sql.bind(*mailbox_id).and("folder_id = ", *folder_id);
                add_terms(&mut sql, session.dialect(), *mailbox_id, terms);
                sql.push(" ORDER BY uid");
                session.records(sql.sql(), sql.parameters(), Row::int).await
            })
        })
        .await
    }

    pub async fn uids(
        &self,
        mailbox_id: Uuid,
        folder_id: Uuid,
        uids: &MailUids,
        changed_since: i64,
    ) -> Result<Vec<MailUidEntry>> {
        check_uids(uids)?;
        let input = (mailbox_id, folder_id, uids.clone(), changed_since);
        self.read(input, |session, (mailbox_id, folder_id, uids, changed_since)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(
                    "SELECT uid, id, change_sequence, seen, flagged, answered, forwarded, draft, deleted, keywords \
                     FROM mail_message WHERE mailbox_id = ",
                );
                sql.bind(*mailbox_id).and("folder_id = ", *folder_id);
                add_uids(&mut sql, "uid", uids);
                add_changed_since(&mut sql, *changed_since);
                sql.push(" ORDER BY uid");
                let read = |row: &mut Row| {
                    Ok(MailUidEntry {
                        uid: row.int()?,
                        message_id: row.id()?,
                        change_sequence: row.int()?,
                        flags: read_flags(row)?,
                        keywords: row.text()?,
                    })
                };
                session.records(sql.sql(), sql.parameters(), read).await
            })
        })
        .await
    }

    pub async fn removed_uids(&self, mailbox_id: Uuid, folder_id: Uuid, since: i64) -> Result<Option<Vec<i64>>> {
        self.read((mailbox_id, folder_id, since), |session, (mailbox_id, folder_id, since)| {
            Box::pin(async move {
                let oldest = "SELECT oldest_change FROM mail_state WHERE mailbox_id = $1";
                let oldest = session.record(oldest, &values![*mailbox_id], Row::int).await?.unwrap_or(0);
                if *since < oldest {
                    return Ok(None);
                }

                let sql = "SELECT uid FROM mail_removal WHERE mailbox_id = $1 AND folder_id = $2 \
                    AND change_sequence > $3 ORDER BY uid";
                session.records(sql, &values![*mailbox_id, *folder_id, *since], Row::int).await.map(Some)
            })
        })
        .await
    }

    pub async fn changes(&self, mailbox_id: Uuid, since: i64, limit: usize) -> Result<MailChanges> {
        let limit = limit.clamp(1, MAX_BATCH);
        self.read((mailbox_id, since, limit), |session, (mailbox_id, since, limit)| {
            Box::pin(find_changes(session, *mailbox_id, *since, *limit))
        })
        .await
    }

    pub async fn find_contacts(&self, mailbox_id: Uuid, part: &str, limit: usize) -> Result<Vec<MailContact>> {
        if !text::is_storable(part) {
            return Ok(Vec::new());
        }

        let part = text::normalize_name(part);
        self.read((mailbox_id, part, limit.clamp(1, MAX_CONTACTS)), |session, (mailbox_id, part, limit)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new("SELECT address, name FROM mail_contact WHERE mailbox_id = ");
                sql.bind(*mailbox_id);
                if !part.is_empty() {
                    let pattern = format!("%{}%", text::escape_like(part));
                    sql.push(" AND (address LIKE ").bind(pattern.clone()).push(" ESCAPE '\\' OR ");
                    sql.push(&session.dialect().contains_ignoring_case("name")).bind(pattern).push(" ESCAPE '\\')");
                }

                sql.push(" ORDER BY times_written DESC, last_written_at DESC, address LIMIT ").bind(*limit);
                let read = |row: &mut Row| Ok(MailContact { address: row.text()?, name: row.opt_text()? });
                session.records(sql.sql(), sql.parameters(), read).await
            })
        })
        .await
    }

    pub async fn unknown_contacts(&self, mailbox_id: Uuid, addresses: &[String]) -> Result<Vec<String>> {
        let mut seen = HashSet::new();
        let wanted: Vec<String> =
            addresses.iter().map(|address| address.to_lowercase()).filter(|key| seen.insert(key.clone())).collect();
        let mut known = HashSet::new();
        for addresses in wanted.chunks(IDS_AT_ONCE) {
            let found = self
                .read((mailbox_id, addresses.to_vec()), |session, (mailbox_id, addresses)| {
                    Box::pin(async move {
                        let mut sql = SqlBuilder::new("SELECT address FROM mail_contact WHERE mailbox_id = ");
                        let addresses: Vec<&String> = addresses.iter().collect();
                        sql.bind(*mailbox_id).push(" AND address IN ").in_list(&addresses);
                        session.records(sql.sql(), sql.parameters(), Row::text).await
                    })
                })
                .await?;
            known.extend(found);
        }

        Ok(wanted.into_iter().filter(|address| !known.contains(address)).collect())
    }

    pub async fn unseen_in_inboxes(&self, mailbox_ids: &[Uuid]) -> Result<Vec<(Uuid, i64)>> {
        let mut unseen = Vec::with_capacity(mailbox_ids.len());
        for ids in mailbox_ids.chunks(IDS_AT_ONCE) {
            let found = self
                .read(ids.to_vec(), |session, ids| {
                    Box::pin(async move {
                        let mut sql = SqlBuilder::new("SELECT mailbox_id, unseen_count FROM mail_folder WHERE role = ");
                        sql.bind(MailFolderRole::Inbox).push(" AND mailbox_id IN ").in_list(ids);
                        let read = |row: &mut Row| Ok((row.id()?, row.int()?));
                        session.records(sql.sql(), sql.parameters(), read).await
                    })
                })
                .await?;
            unseen.extend(found);
        }

        Ok(unseen)
    }

    pub async fn usage(&self, mailbox_ids: &[Uuid]) -> Result<Vec<MailboxUsage>> {
        let mut usage = Vec::with_capacity(mailbox_ids.len());
        for ids in mailbox_ids.chunks(IDS_AT_ONCE) {
            let found = self
                .read(ids.to_vec(), |session, ids| {
                    Box::pin(async move {
                        let mut sql = SqlBuilder::new(
                            "SELECT mailbox_id, used_bytes, message_count, change_sequence FROM mail_state \
                             WHERE mailbox_id IN ",
                        );
                        sql.in_list(ids);
                        session.records(sql.sql(), sql.parameters(), read_usage).await
                    })
                })
                .await?;
            usage.extend(found);
        }

        Ok(usage)
    }

    pub async fn usage_of_tenants(&self, tenant_ids: &[Uuid]) -> Result<Vec<TenantMailUsage>> {
        self.read(tenant_ids.to_vec(), |session, tenant_ids| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(
                    "SELECT tenant_id, CAST(SUM(used_bytes) AS bigint), CAST(SUM(message_count) AS bigint) \
                     FROM mail_state WHERE tenant_id IN ",
                );
                sql.in_list(tenant_ids).push(" GROUP BY tenant_id");
                let read = |row: &mut Row| {
                    Ok(TenantMailUsage { tenant_id: row.id()?, used_bytes: row.int()?, message_count: row.int()? })
                };
                session.records(sql.sql(), sql.parameters(), read).await
            })
        })
        .await
    }
}

struct Search {
    mailbox_id: Uuid,
    query: MailQuery,
    terms: Vec<String>,
    position: Position,
    limit: usize,
}

impl Search {
    async fn run(&self, session: &mut Session) -> Result<Vec<MailMessage>> {
        let query = &self.query;
        let mut sql = SqlBuilder::new(stored::select_sql::<MessageRow>("WHERE mailbox_id = "));
        sql.bind(self.mailbox_id);
        if !self.terms.is_empty() {
            add_terms(&mut sql, session.dialect(), self.mailbox_id, &self.terms);
        }

        match query.folder_id {
            Some(folder_id) => {
                sql.and("folder_id = ", folder_id);
            }
            None if !query.includes_discarded => {
                sql.push(" AND discarded_at IS NULL");
            }
            None => {}
        }

        let from = query.from.as_deref().map(text::normalize_name).filter(|from| !from.is_empty());
        if let Some(from) = from {
            let pattern = format!("%{}%", text::escape_like(&from));
            sql.push(" AND (from_address LIKE ").bind(pattern.clone()).push(" ESCAPE '\\' OR ");
            sql.push(&session.dialect().contains_ignoring_case("from_name")).bind(pattern).push(" ESCAPE '\\')");
        }

        if let Some(keyword) = &query.keyword {
            let pattern = format!("% {} %", text::escape_like(&keyword.to_lowercase()));
            sql.push(" AND ' ' || keywords || ' ' LIKE ").bind(pattern).push(" ESCAPE '\\'");
        }

        if let Some(has_attachment) = query.has_attachment {
            sql.push(if has_attachment { " AND attachment_count > 0" } else { " AND attachment_count = 0" });
        }

        sql.and_if("seen = ", query.is_seen)
            .and_if("flagged = ", query.is_flagged)
            .and_if("received_at >= ", query.after)
            .and_if("received_at < ", query.before);
        add_position(&mut sql, "(received_at, id)", self.position);
        sql.push(" ORDER BY received_at DESC, id DESC LIMIT ").bind(self.limit + 1);
        session.records(sql.sql(), sql.parameters(), MessageRow::read).await.map(messages_of)
    }
}

fn add_terms(sql: &mut SqlBuilder<'_>, dialect: Dialect, mailbox_id: Uuid, terms: &[String]) {
    let mailbox_term = search_terms::mailbox_term(mailbox_id);
    match dialect {
        Dialect::Sqlite => {
            let terms: String = terms.iter().map(|term| format!(" AND \"{term}\"*")).collect();
            sql.push(" AND search_key IN (SELECT rowid FROM mail_search_fts WHERE mail_search_fts MATCH ")
                .bind(format!("\"{mailbox_term}\"{terms}"))
                .push(")");
        }
        Dialect::Postgres => {
            let terms: String = terms.iter().map(|term| format!(" & '{term}':*")).collect();
            sql.push(" AND id IN (SELECT message_id FROM mail_search WHERE mailbox_id = ")
                .bind(mailbox_id)
                .push(" AND array_to_tsvector(string_to_array(terms, ' ')) @@ CAST(CAST(")
                .bind(format!("'{mailbox_term}'{terms}"))
                .push(" AS text) AS tsquery))");
        }
    }
}

fn check_uids(uids: &MailUids) -> Result<()> {
    if matches!(uids, MailUids::Listed(uids) if uids.len() > MAX_BATCH) {
        return Err(StorageError::invalid_input(format!("At most {MAX_BATCH} messages are listed in one call.")));
    }

    Ok(())
}

fn add_uids(sql: &mut SqlBuilder<'_>, column: &str, uids: &MailUids) {
    match uids {
        MailUids::Range(range) => {
            sql.push(&format!(" AND {column} >= ")).bind(*range.start());
            sql.push(&format!(" AND {column} <= ")).bind(*range.end());
        }
        MailUids::Listed(uids) => {
            sql.push(&format!(" AND {column} IN ")).in_list(uids);
        }
    }
}

fn add_changed_since(sql: &mut SqlBuilder<'_>, changed_since: i64) {
    if changed_since > 0 {
        sql.and("change_sequence > ", changed_since);
    }
}

fn add_position(sql: &mut SqlBuilder<'_>, columns: &str, position: Position) {
    if let Some((at, id)) = position {
        sql.push(&format!(" AND {columns} < (")).bind(at).push(", ").bind(id).push(")");
    }
}

async fn find_changes(session: &mut Session, mailbox_id: Uuid, since: i64, limit: usize) -> Result<MailChanges> {
    let sql = "SELECT change_sequence, oldest_change FROM mail_state WHERE mailbox_id = $1";
    let state = session.record(sql, &values![mailbox_id], |row| Ok((row.int()?, row.int()?))).await?;
    let Some((latest, oldest)) = state else {
        return Ok(MailChanges::default());
    };
    if !(oldest..=latest).contains(&since) {
        return Ok(MailChanges { next_since: latest, needs_resync: true, ..MailChanges::default() });
    }

    let range = "WHERE mailbox_id = $1 AND change_sequence > $2 AND change_sequence <= $3 \
        ORDER BY change_sequence LIMIT $4";
    let parameters = values![mailbox_id, since, latest, limit + 1];
    let mut messages: Vec<MailMessage> = stored::select(session, range, &parameters).await.map(messages_of)?;
    let removals = format!("SELECT folder_id, uid, message_id, change_sequence, moved FROM mail_removal {range}");
    let mut removals = session.records(&removals, &parameters, read_removal).await?;
    let before_first_cut = [
        messages.get(limit).map(|message| message.change_sequence - 1),
        removals.get(limit).map(|removal| removal.change_sequence - 1),
    ];
    let next_since = before_first_cut.into_iter().flatten().fold(latest, i64::min);
    messages.retain(|message| message.change_sequence <= next_since);
    removals.retain(|removal| removal.change_sequence <= next_since);
    let folders = format!("SELECT {FOLDER_COLUMNS} FROM mail_folder WHERE mailbox_id = $1 AND change_sequence > $2");
    let folders = session.records(&folders, &values![mailbox_id, since], read_folder).await?;
    Ok(MailChanges {
        next_since,
        has_more: next_since < latest,
        needs_resync: false,
        folders: sorted(folders),
        messages,
        removals,
    })
}

fn messages_of(rows: Vec<MessageRow>) -> Vec<MailMessage> {
    rows.into_iter().map(|row| row.message).collect()
}

fn read_thread(row: &mut Row) -> Result<MailThread> {
    Ok(MailThread {
        id: row.id()?,
        folder_id: row.id()?,
        latest_at: row.time()?,
        message_count: row.int()?,
        unseen_count: row.int()?,
        latest: MessageRow::read(row)?.message,
    })
}

fn read_thread_entry(row: &mut Row) -> Result<MailThreadEntry> {
    Ok(MailThreadEntry {
        thread_id: row.id()?,
        kind: row.kind()?,
        from_name: row.opt_text()?,
        from_address: row.opt_text()?,
        is_flagged: row.flag()?,
        is_draft: row.flag()?,
        has_attachment: row.int()? > 0,
        keywords: row.text()?,
    })
}

fn read_body(row: &mut Row) -> Result<MailBody> {
    let (id, raw) = (row.id()?, row.bytes()?);
    Ok(MailBody { id, content: StoredBody::new(raw, row.opt_text()?), size: row.int()? })
}

fn read_removal(row: &mut Row) -> Result<MailRemoval> {
    Ok(MailRemoval {
        folder_id: row.id()?,
        uid: row.int()?,
        message_id: row.id()?,
        change_sequence: row.int()?,
        was_moved: row.flag()?,
    })
}

fn read_usage(row: &mut Row) -> Result<MailboxUsage> {
    Ok(MailboxUsage {
        mailbox_id: row.id()?,
        used_bytes: row.int()?,
        message_count: row.int()?,
        change_sequence: row.int()?,
    })
}
