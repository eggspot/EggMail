use std::collections::{BTreeMap, BTreeSet, HashSet};

use eggmail_core::ids;
use time::OffsetDateTime;
use uuid::Uuid;

use super::holds::{self, RELEASE_BODY};
use super::message_rows::{self, MessageRow, join_keywords};
use super::open_mailbox::OpenMailbox;
use super::{MAX_BATCH, MailStore, check_batch, lookups, random_bits};
use crate::engine::{MAX_HEADER_BLOCK, Row, Session, SqlBuilder, Statement, values};
use crate::error::{Result, StorageError};
use crate::records::{
    BodyKind, MailApprovalState, MailChangedMessage, MailDestination, MailDuplicateRule, MailFlags, MailMessage,
    MailRemoval, MailStoreResult, MailUpdate, MailUpdateRefusal, MailUpdateResult, NewMailMessage,
};
use crate::rules::search_terms;
use crate::stores::object_bodies;
use crate::stores::stored::{self, Stored as _};
use crate::{instants, text};

const MAX_HEADER_ID_BYTES: usize = 998;
const MAX_CONTACT_BYTES: usize = 320;
const REFERENCES_LOOKED_UP: usize = 20;

const BLANK_LINE: &[u8] = b"\r\n\r\n";

const INSERT_BODY: &str = "INSERT INTO mail_body (mailbox_id, id, object_key, raw, header, size, digest, \
    reference_count, created_at) VALUES ($1, $2, $3, $4, $5, $6, $7, 1, $8)";
const INSERT_SEARCH: &str =
    "INSERT INTO mail_search (mailbox_id, message_id, search_key, terms) VALUES ($1, $2, $3, $4)";
const COPY_SEARCH: &str = "INSERT INTO mail_search (mailbox_id, message_id, search_key, terms) \
    SELECT mailbox_id, coalesce($3, message_id), coalesce($4, search_key), terms FROM mail_search \
    WHERE mailbox_id = $1 AND message_id = $2";
const REMEMBER_CONTACT: &str = "INSERT INTO mail_contact (mailbox_id, address, name, times_written, last_written_at) \
    VALUES ($1, $2, $3, 1, $4) ON CONFLICT (mailbox_id, address) DO UPDATE SET \
    times_written = mail_contact.times_written + 1, last_written_at = CASE WHEN \
    excluded.last_written_at > mail_contact.last_written_at THEN excluded.last_written_at \
    ELSE mail_contact.last_written_at END, \
    name = COALESCE(excluded.name, mail_contact.name)";
const INSERT_REMOVAL: &str = "INSERT INTO mail_removal (mailbox_id, folder_id, uid, message_id, change_sequence, \
    moved, removed_at) VALUES ($1, $2, $3, $4, $5, $6, $7)";
const REFERENCE_BODY: &str =
    "UPDATE mail_body SET reference_count = reference_count + 1 WHERE mailbox_id = $1 AND id = $2";

impl MailStore {
    pub async fn add(&self, messages: Vec<NewMailMessage>) -> Result<Vec<MailStoreResult>> {
        check_ids(&messages)?;
        self.write(messages, |session, messages| Box::pin(add_all(session, messages))).await
    }

    pub async fn known_messages(&self, mailbox_id: Uuid, messages: &[(String, i64)]) -> Result<HashSet<(String, i64)>> {
        if messages.len() > MAX_BATCH {
            return Err(StorageError::invalid_input(format!(
                "At most {MAX_BATCH} messages are looked up in one call."
            )));
        }

        let ids: Vec<String> = messages.iter().filter_map(|(id, _)| header_id(Some(id))).collect();
        let stored: HashSet<(String, i64)> = self
            .read((mailbox_id, ids), |session, (mailbox_id, ids)| {
                Box::pin(async move {
                    let mut sql =
                        SqlBuilder::new("SELECT message_id_header, size FROM mail_message WHERE mailbox_id = ");
                    sql.bind(*mailbox_id).push(" AND message_id_header IN ");
                    sql.in_list(&ids.iter().collect::<Vec<_>>());
                    let read = |row: &mut Row| Ok((row.text()?, row.int()?));
                    session.records(sql.sql(), sql.parameters(), read).await.map(|rows| rows.into_iter().collect())
                })
            })
            .await?;
        let is_stored =
            |(id, size): &&(String, i64)| header_id(Some(id)).is_some_and(|id| stored.contains(&(id, *size)));
        Ok(messages.iter().filter(is_stored).cloned().collect())
    }

    pub async fn replace_draft(
        &self,
        previous_id: Option<Uuid>,
        draft: NewMailMessage,
        now: OffsetDateTime,
    ) -> Result<MailStoreResult> {
        check_ids(std::slice::from_ref(&draft))?;
        let delete_after = self.shared.delete_objects_after(now);
        self.write((previous_id, draft, now, delete_after), |session, (previous_id, draft, now, delete_after)| {
            Box::pin(replace_draft(session, *previous_id, draft, *now, *delete_after))
        })
        .await
    }

    pub async fn update(
        &self,
        mailbox_id: Uuid,
        message_ids: &[Uuid],
        update: MailUpdate,
        now: OffsetDateTime,
    ) -> Result<MailUpdateResult> {
        check_batch(message_ids)?;
        self.write((mailbox_id, message_ids.to_vec(), update, now), |session, (mailbox_id, ids, update, now)| {
            Box::pin(update_messages(session, *mailbox_id, ids, update, *now))
        })
        .await
    }

    pub async fn copy(
        &self,
        mailbox_id: Uuid,
        message_ids: &[Uuid],
        folder_id: Uuid,
        quota_bytes: Option<i64>,
        now: OffsetDateTime,
    ) -> Result<MailUpdateResult> {
        check_batch(message_ids)?;
        let input = (mailbox_id, message_ids.to_vec(), folder_id, quota_bytes, now);
        self.write(input, |session, (mailbox_id, ids, folder_id, quota_bytes, now)| {
            Box::pin(copy_messages(session, *mailbox_id, ids, *folder_id, *quota_bytes, *now))
        })
        .await
    }

    pub async fn delete(
        &self,
        mailbox_id: Uuid,
        message_ids: &[Uuid],
        now: OffsetDateTime,
    ) -> Result<Vec<MailRemoval>> {
        check_batch(message_ids)?;
        let delete_after = self.shared.delete_objects_after(now);
        self.write((mailbox_id, message_ids.to_vec(), now, delete_after), |session, (mailbox_id, ids, now, after)| {
            Box::pin(async move {
                let Some(mut mailbox) = OpenMailbox::open(session, *mailbox_id).await? else {
                    return Ok(Vec::new());
                };
                let rows = message_rows::load(mailbox.session, *mailbox_id, ids).await?;
                let removals = remove(&mut mailbox, &rows, *now, *after).await?;
                mailbox.save(true).await?;
                Ok(removals)
            })
        })
        .await
    }
}

fn check_ids(messages: &[NewMailMessage]) -> Result<()> {
    if messages.iter().any(|message| message.id.get_version_num() != 7) {
        return Err(StorageError::invalid_input("A mail message id must be a version 7 UUID."));
    }

    Ok(())
}

async fn add_all(session: &mut Session, messages: &[NewMailMessage]) -> Result<Vec<MailStoreResult>> {
    let mut by_mailbox: BTreeMap<Uuid, Vec<usize>> = BTreeMap::new();
    for (position, message) in messages.iter().enumerate() {
        by_mailbox.entry(message.mailbox_id).or_default().push(position);
    }

    let last_mailbox = by_mailbox.keys().next_back().copied();
    let mut results = vec![MailStoreResult::FolderNotFound; messages.len()];
    for (mailbox_id, positions) in by_mailbox {
        let first = &messages[positions[0]];
        let mut mailbox = OpenMailbox::open_or_create(session, first.tenant_id, mailbox_id, first.received_at).await?;
        for position in positions {
            results[position] = add(&mut mailbox, &messages[position], 0).await?;
        }

        mailbox.save(Some(mailbox_id) == last_mailbox).await?;
    }

    Ok(results)
}

async fn replace_draft(
    session: &mut Session,
    previous_id: Option<Uuid>,
    draft: &NewMailMessage,
    now: OffsetDateTime,
    delete_after: OffsetDateTime,
) -> Result<MailStoreResult> {
    let mut mailbox =
        OpenMailbox::open_or_create(session, draft.tenant_id, draft.mailbox_id, draft.received_at).await?;
    let mut previous = match previous_id {
        Some(id) => message_rows::load(mailbox.session, draft.mailbox_id, &[id]).await?,
        None => Vec::new(),
    };
    previous.retain(|row| row.message.flags.contains(MailFlags::DRAFT));
    let freed_bytes = previous.iter().map(|row| row.message.size).sum();
    let result = add(&mut mailbox, draft, freed_bytes).await?;
    if let MailStoreResult::Stored(stored) = &result {
        let sql = "UPDATE mail_approval SET draft_id = $3 WHERE mailbox_id = $1 AND draft_id = $2 AND state = $4";
        for row in &previous {
            let moved = values![draft.mailbox_id, row.message.id, stored.id, MailApprovalState::Waiting];
            mailbox.session.execute(sql, &moved).await?;
        }

        remove(&mut mailbox, &previous, now, delete_after).await?;
    }

    mailbox.save(true).await?;
    Ok(result)
}

async fn add(mailbox: &mut OpenMailbox<'_>, new: &NewMailMessage, freed_bytes: i64) -> Result<MailStoreResult> {
    let Some(position) = mailbox.position_of(new.destination) else {
        return Ok(MailStoreResult::FolderNotFound);
    };
    let (folder_id, discards_mail) = (mailbox.folders[position].id, mailbox.folders[position].role.discards_mail());
    let message_id_header = header_id(new.message_id_header.as_deref());
    if let Some(duplicate) = find_duplicate(mailbox, new, message_id_header.as_deref(), folder_id).await? {
        return Ok(MailStoreResult::Duplicate(Box::new(duplicate)));
    }

    if new.quota_bytes.is_some_and(|quota| mailbox.state.used_bytes - freed_bytes + new.size > quota) {
        return Ok(MailStoreResult::OverQuota);
    }

    let thread_id = find_thread(mailbox, new).await?.unwrap_or(new.id);
    let change_sequence = mailbox.next_change();
    let received_at = instants::normalize(new.received_at);
    let clean = |text: &Option<String>| text.as_deref().map(|text| text::clean(text).into_owned());
    let folder = &mut mailbox.folders[position];
    let message = MailMessage {
        mailbox_id: new.mailbox_id,
        id: new.id,
        thread_id,
        folder_id,
        uid: folder.uid_next,
        change_sequence,
        added_sequence: change_sequence,
        kind: new.kind,
        received_at,
        sent_at: new.sent_at.map(instants::normalize),
        message_id_header,
        in_reply_to: clean(&new.in_reply_to),
        reference_ids: (!new.references.is_empty()).then(|| text::clean(&new.references.join(" ")).into_owned()),
        subject: clean(&new.subject),
        from_name: clean(&new.from_name),
        from_address: clean(&new.from_address).map(|address| address.to_lowercase()),
        addresses_json: new.addresses_json.clone(),
        snippet: text::clean(&new.snippet).into_owned(),
        size: new.size,
        flags: new.flags,
        keywords: join_keywords(new.keywords.iter().map(String::as_str)),
        attachment_count: new.attachment_count,
        structure_json: new.structure_json.clone(),
        verdict_json: new.verdict_json.clone(),
        outbound_message_id: new.outbound_message_id,
        delivery_json: new.delivery_json.clone(),
    };
    let row = MessageRow { message, body_id: new.id, discarded_at: discards_mail.then_some(received_at) };
    folder.uid_next += 1;
    folder.message_count += 1;
    folder.unseen_count += i64::from(row.is_unseen());
    folder.change_sequence = change_sequence;
    mailbox.state.used_bytes += new.size;
    mailbox.state.message_count += 1;
    mailbox.mark_thread_grown(folder_id, thread_id);
    insert(mailbox.session, new, &row).await?;
    Ok(MailStoreResult::Stored(Box::new(row.message)))
}

async fn insert(session: &mut Session, new: &NewMailMessage, row: &MessageRow) -> Result<()> {
    let (raw, header): (&[u8], Option<&[u8]>) =
        if new.object_key.is_some() { (&[], header_block_of(&new.raw)) } else { (&new.raw, None) };
    let received_at = row.message.received_at;
    let body = values![new.mailbox_id, new.id, &new.object_key, raw, header, new.size, &new.digest, received_at];
    let terms = search_terms::document(new.mailbox_id, &new.search_terms);
    let mut statements = vec![
        Statement::new(INSERT_BODY, body),
        Statement::new(stored::insert_sql::<MessageRow>(), row.values()),
        Statement::new(INSERT_SEARCH, values![new.mailbox_id, new.id, random_bits(new.id), terms]),
    ];
    let mut remembered = HashSet::new();
    for contact in &new.written_to {
        let address = contact.address.to_lowercase();
        if address.len() <= MAX_CONTACT_BYTES && remembered.insert(address.clone()) {
            let parameters = values![new.mailbox_id, address, &contact.name, received_at];
            statements.push(Statement::new(REMEMBER_CONTACT, parameters));
        }
    }

    session.execute_all(&statements).await.map(drop)
}

fn header_block_of(raw: &[u8]) -> Option<&[u8]> {
    let searched = &raw[..raw.len().min(MAX_HEADER_BLOCK + BLANK_LINE.len() - 1)];
    let blank_line = searched.windows(BLANK_LINE.len()).position(|window| window == BLANK_LINE)?;
    Some(&raw[..blank_line + BLANK_LINE.len()])
}

fn header_id(id: Option<&str>) -> Option<String> {
    id.map(text::clean).filter(|id| (1..=MAX_HEADER_ID_BYTES).contains(&id.len())).map(|id| id.into_owned())
}

async fn find_duplicate(
    mailbox: &mut OpenMailbox<'_>,
    new: &NewMailMessage,
    message_id_header: Option<&str>,
    folder_id: Uuid,
) -> Result<Option<MailMessage>> {
    let found = match (new.duplicate_rule, message_id_header) {
        (MailDuplicateRule::SameIdInFolder, Some(message_id_header)) => {
            let parameters = values![mailbox.id, message_id_header, folder_id];
            stored::select_one::<MessageRow>(mailbox.session, lookups::SAME_ID_IN_FOLDER, &parameters).await?
        }
        (MailDuplicateRule::SameMessageInMailbox, _) => {
            let parameters = values![mailbox.id, &new.digest];
            stored::select_one::<MessageRow>(mailbox.session, lookups::SAME_CONTENT, &parameters).await?
        }
        _ => None,
    };
    Ok(found.map(|row| row.message))
}

async fn find_thread(mailbox: &mut OpenMailbox<'_>, new: &NewMailMessage) -> Result<Option<Uuid>> {
    let newest_references = new.references.iter().rev().take(REFERENCES_LOOKED_UP);
    let candidates: Vec<String> =
        new.in_reply_to.iter().chain(newest_references).filter_map(|id| header_id(Some(id))).collect();
    if candidates.is_empty() {
        return Ok(None);
    }

    let sql = lookups::threads_by_header_id(mailbox.id, &candidates.iter().collect::<Vec<_>>());
    let read = |row: &mut Row| Ok((row.id()?, row.text()?, row.id()?));
    let known = mailbox.session.records(sql.sql(), sql.parameters(), read).await?;
    let thread_of = |candidate: &String| {
        let answered = known.iter().filter(|(_, message_id_header, _)| message_id_header == candidate);
        answered.min_by_key(|(id, _, _)| *id).map(|(_, _, thread_id)| *thread_id)
    };
    Ok(candidates.iter().find_map(thread_of))
}

async fn update_messages(
    session: &mut Session,
    mailbox_id: Uuid,
    message_ids: &[Uuid],
    update: &MailUpdate,
    now: OffsetDateTime,
) -> Result<MailUpdateResult> {
    let Some(mut mailbox) = OpenMailbox::open(session, mailbox_id).await? else {
        return Ok(MailUpdateResult::default());
    };
    let target = match update.move_to_folder_id {
        None => None,
        Some(id) => match mailbox.position_of(MailDestination::Folder(id)) {
            Some(position) => Some(position),
            None => return Ok(MailUpdateResult::refused(MailUpdateRefusal::FolderNotFound)),
        },
    };
    let mut result = MailUpdateResult::default();
    let mut changed_rows = Vec::new();
    let mut removals = Vec::new();
    for mut row in message_rows::load(mailbox.session, mailbox_id, message_ids).await? {
        if update.unchanged_since.is_some_and(|sequence| row.message.change_sequence > sequence) {
            result.skipped_as_modified.push(row.message.id);
            continue;
        }

        let (previous_folder_id, previous_uid) = (row.message.folder_id, row.message.uid);
        let source = mailbox.position_of_folder(previous_folder_id)?;
        let target = target.filter(|target| *target != source);
        let was_unseen = row.is_unseen();
        let is_changed = apply(&mut row.message, update);
        if !is_changed && target.is_none() {
            continue;
        }

        let change_sequence = mailbox.next_change();
        row.message.change_sequence = change_sequence;
        mailbox.folders[source].change_sequence = change_sequence;
        mailbox.folders[source].unseen_count -= i64::from(was_unseen);
        match target {
            None => {
                mailbox.folders[source].unseen_count += i64::from(row.is_unseen());
                mailbox.mark_thread_grown(previous_folder_id, row.message.thread_id);
            }
            Some(target) => {
                removals.push(removal_of(&row.message, true));
                mailbox.folders[source].message_count -= 1;
                move_into(&mut mailbox, &mut row, target, now);
                mailbox.mark_thread_shrunk(previous_folder_id, row.message.thread_id);
            }
        }

        result.changed.push(MailChangedMessage { previous_folder_id, previous_uid, message: row.message.clone() });
        changed_rows.push(row);
    }

    let mut statements: Vec<Statement<'_>> =
        removals.iter().map(|removal| insert_removal(mailbox_id, removal, now)).collect();
    statements.extend(changed_rows.iter().map(MessageRow::change));
    mailbox.session.execute_all(&statements).await?;
    mailbox.save(true).await?;
    Ok(result)
}

fn apply(message: &mut MailMessage, update: &MailUpdate) -> bool {
    let flags = message.flags.without(update.clear) | update.set;
    let removed: HashSet<String> = update.remove_keywords.iter().map(|keyword| keyword.to_lowercase()).collect();
    let kept = message.keywords.split(' ').filter(|keyword| !removed.contains(*keyword));
    let keywords = join_keywords(kept.chain(update.add_keywords.iter().map(String::as_str)));
    let received_at = update.received_at.map_or(message.received_at, instants::normalize);
    if flags == message.flags && keywords == message.keywords && received_at == message.received_at {
        return false;
    }

    message.received_at = received_at;
    message.flags = flags;
    message.keywords = keywords;
    true
}

fn move_into(mailbox: &mut OpenMailbox<'_>, row: &mut MessageRow, target: usize, now: OffsetDateTime) {
    let folder = &mut mailbox.folders[target];
    row.message.folder_id = folder.id;
    row.message.uid = folder.uid_next;
    row.message.added_sequence = row.message.change_sequence;
    row.discarded_at =
        folder.role.discards_mail().then(|| row.discarded_at.unwrap_or_else(|| instants::normalize(now)));
    folder.uid_next += 1;
    folder.message_count += 1;
    folder.unseen_count += i64::from(row.is_unseen());
    folder.change_sequence = row.message.change_sequence;
    let folder_id = folder.id;
    mailbox.mark_thread_grown(folder_id, row.message.thread_id);
}

async fn copy_messages(
    session: &mut Session,
    mailbox_id: Uuid,
    message_ids: &[Uuid],
    folder_id: Uuid,
    quota_bytes: Option<i64>,
    now: OffsetDateTime,
) -> Result<MailUpdateResult> {
    let not_found = MailUpdateResult::refused(MailUpdateRefusal::FolderNotFound);
    let Some(mut mailbox) = OpenMailbox::open(session, mailbox_id).await? else {
        return Ok(not_found);
    };
    let Some(target) = mailbox.position_of(MailDestination::Folder(folder_id)) else {
        return Ok(not_found);
    };
    let sources = message_rows::load(mailbox.session, mailbox_id, message_ids).await?;
    let added_bytes: i64 = sources.iter().map(|row| row.message.size).sum();
    if quota_bytes.is_some_and(|quota| mailbox.state.used_bytes + added_bytes > quota) {
        return Ok(MailUpdateResult::refused(MailUpdateRefusal::OverQuota));
    }

    let mut copies = Vec::with_capacity(sources.len());
    for source in &sources {
        let mut copy = source.clone();
        copy.message.id = ids::new_id_at(now);
        copy.message.outbound_message_id = None;
        copy.message.change_sequence = mailbox.next_change();
        copy.discarded_at = None;
        move_into(&mut mailbox, &mut copy, target, now);
        copies.push(copy);
    }

    mailbox.state.used_bytes += added_bytes;
    mailbox.state.message_count += i64::try_from(copies.len()).unwrap_or(i64::MAX);
    let insert = stored::insert_sql::<MessageRow>();
    let mut statements = Vec::with_capacity(copies.len() * 3);
    for (source, copy) in sources.iter().zip(&copies) {
        let id = copy.message.id;
        statements.push(Statement::new(insert.as_str(), copy.values()));
        statements.push(Statement::new(COPY_SEARCH, values![mailbox_id, source.message.id, id, random_bits(id)]));
        statements.push(Statement::new(REFERENCE_BODY, values![mailbox_id, source.body_id]));
    }

    mailbox.session.execute_all(&statements).await?;
    mailbox.save(true).await?;
    let changed = sources.iter().zip(&copies).map(|(source, copy)| MailChangedMessage {
        previous_folder_id: source.message.folder_id,
        previous_uid: source.message.uid,
        message: copy.message.clone(),
    });
    Ok(MailUpdateResult { changed: changed.collect(), ..MailUpdateResult::default() })
}

pub(super) async fn remove(
    mailbox: &mut OpenMailbox<'_>,
    rows: &[MessageRow],
    now: OffsetDateTime,
    delete_after: OffsetDateTime,
) -> Result<Vec<MailRemoval>> {
    if rows.is_empty() {
        return Ok(Vec::new());
    }

    let mailbox_id = mailbox.id;
    let mut removals = Vec::with_capacity(rows.len());
    for row in rows {
        let position = mailbox.position_of_folder(row.message.folder_id)?;
        let change_sequence = mailbox.next_change();
        let folder = &mut mailbox.folders[position];
        folder.message_count -= 1;
        folder.unseen_count -= i64::from(row.is_unseen());
        folder.change_sequence = change_sequence;
        mailbox.state.used_bytes -= row.message.size;
        mailbox.state.message_count -= 1;
        mailbox.mark_thread_shrunk(row.message.folder_id, row.message.thread_id);
        removals.push(MailRemoval { change_sequence, ..removal_of(&row.message, false) });
    }

    let is_held =
        |row: &&MessageRow| mailbox.state.is_on_hold && !row.message.flags.contains(MailFlags::DRAFT);
    let held: Vec<Uuid> = rows.iter().filter(is_held).map(|row| row.message.id).collect();
    let released = rows.iter().filter(|row| !is_held(row));
    let message_ids: Vec<Uuid> = rows.iter().map(|row| row.message.id).collect();
    let body_ids: Vec<Uuid> = rows.iter().map(|row| row.body_id).collect::<BTreeSet<_>>().into_iter().collect();
    let unused_bodies = |sql: &mut SqlBuilder<'_>| {
        sql.push("mailbox_id = ").bind(mailbox_id).push(" AND id IN ").in_list(&body_ids);
        sql.push(" AND reference_count <= 0");
    };
    let of_messages = |sql: &str| {
        let mut sql = SqlBuilder::new(sql);
        sql.bind(mailbox_id);
        sql
    };
    let mut delete_search = of_messages("DELETE FROM mail_search WHERE mailbox_id = ");
    delete_search.push(" AND message_id IN ").in_list(&message_ids);
    let mut delete_messages = of_messages("DELETE FROM mail_message WHERE mailbox_id = ");
    delete_messages.push(" AND id IN ").in_list(&message_ids);
    let mut delete_approvals = of_messages("DELETE FROM mail_approval WHERE mailbox_id = ");
    delete_approvals.push(" AND state = ").bind(MailApprovalState::Waiting).push(" AND draft_id IN ");
    delete_approvals.in_list(&message_ids);
    let mut delete_timers = of_messages("DELETE FROM mail_timer WHERE mailbox_id = ");
    delete_timers.push(" AND message_id IN ").in_list(&message_ids);
    let mut delete_bodies = SqlBuilder::new("DELETE FROM mail_body WHERE ");
    unused_bodies(&mut delete_bodies);
    let mut statements: Vec<Statement<'_>> =
        removals.iter().map(|removal| insert_removal(mailbox_id, removal, now)).collect();
    if !held.is_empty() {
        statements.push(holds::hold(mailbox_id, &held, now));
    }

    statements.extend(released.map(|row| Statement::new(RELEASE_BODY, values![mailbox_id, row.body_id])));
    statements.extend([
        delete_search.build(),
        delete_messages.build(),
        delete_approvals.build(),
        delete_timers.build(),
        object_bodies::schedule_deletions(BodyKind::Mail, delete_after, unused_bodies),
        delete_bodies.build(),
    ]);
    mailbox.session.execute_all(&statements).await?;
    Ok(removals)
}

fn removal_of(message: &MailMessage, was_moved: bool) -> MailRemoval {
    MailRemoval {
        folder_id: message.folder_id,
        uid: message.uid,
        message_id: message.id,
        change_sequence: message.change_sequence,
        was_moved,
    }
}

fn insert_removal(mailbox_id: Uuid, removal: &MailRemoval, now: OffsetDateTime) -> Statement<'static> {
    let MailRemoval { folder_id, uid, message_id, change_sequence, was_moved } = *removal;
    Statement::new(INSERT_REMOVAL, values![mailbox_id, folder_id, uid, message_id, change_sequence, was_moved, now])
}
