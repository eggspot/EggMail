use time::OffsetDateTime;
use uuid::Uuid;

use super::open_mailbox::OpenMailbox;
use super::upkeep::UPKEEP_BATCH;
use super::{MAX_PAGE_SIZE, MailStore};
use crate::engine::{Row, SqlBuilder, Statement, values};
use crate::error::{Result, StorageError};
use crate::records::{BodyKind, HeldMessage, MailBody, MailQuery, Page, StoredBody};
use crate::rules::search_terms;
use crate::stores::object_bodies;
use crate::stores::stored::{self, Stored as _};
use crate::{cursors, text};

const HOLD: &str = "INSERT INTO held_message (mailbox_id, id, tenant_id, body_id, received_at, removed_at, subject, \
    from_name, from_address, addresses_json, snippet, size, attachment_count, structure_json, terms) \
    SELECT m.mailbox_id, m.id, s.tenant_id, m.body_id, m.received_at, CAST(";
const HELD_COLUMNS: &str = "m.subject, m.from_name, m.from_address, m.addresses_json, m.snippet, m.size, \
    m.attachment_count, m.structure_json, COALESCE(t.terms, '') FROM mail_message m \
    JOIN mail_state s ON s.mailbox_id = m.mailbox_id \
    LEFT JOIN mail_search t ON t.mailbox_id = m.mailbox_id AND t.message_id = m.id WHERE m.mailbox_id = ";
pub(super) const RELEASE_BODY: &str =
    "UPDATE mail_body SET reference_count = reference_count - 1 WHERE mailbox_id = $1 AND id = $2";

pub(super) fn hold(mailbox_id: Uuid, message_ids: &[Uuid], now: OffsetDateTime) -> Statement<'static> {
    let mut sql = SqlBuilder::new(HOLD);
    sql.bind(now)
        .push(" AS timestamptz), ")
        .push(HELD_COLUMNS)
        .bind(mailbox_id)
        .push(" AND m.id IN ")
        .in_list(message_ids);
    sql.build()
}

impl MailStore {
    pub async fn set_hold(&self, mailbox_id: Uuid, is_on_hold: bool) -> Result<()> {
        self.write((mailbox_id, is_on_hold), |session, (mailbox_id, is_on_hold)| {
            Box::pin(async move {
                let Some(mut mailbox) = OpenMailbox::open(session, *mailbox_id).await? else {
                    return Ok(());
                };
                mailbox.state.is_on_hold = *is_on_hold;
                mailbox.save(true).await
            })
        })
        .await
    }

    pub async fn mailboxes_on_hold(&self) -> Result<Vec<Uuid>> {
        self.read((), |session, ()| {
            Box::pin(async move {
                let sql = "SELECT mailbox_id FROM mail_state WHERE is_on_hold = $1";
                session.records(sql, &values![true], Row::id).await
            })
        })
        .await
    }

    pub async fn mailboxes_with_released_mail(&self, limit: usize) -> Result<Vec<Uuid>> {
        self.read(limit, |session, limit| {
            Box::pin(async move {
                let sql = "SELECT DISTINCT h.mailbox_id FROM held_message h LEFT JOIN mail_state s \
                    ON s.mailbox_id = h.mailbox_id WHERE COALESCE(s.is_on_hold, $1) = $1 LIMIT $2";
                session.records(sql, &values![false, *limit], Row::id).await
            })
        })
        .await
    }

    pub async fn held_messages(&self, mailbox_id: Uuid, query: &MailQuery) -> Result<Page<HeldMessage>> {
        let limit = query.limit.clamp(1, MAX_PAGE_SIZE);
        let wanted_text = query.text.as_deref().filter(|text| !text.trim().is_empty());
        let terms = wanted_text.map(search_terms::of_query).unwrap_or_default();
        if wanted_text.is_some() && terms.is_empty() {
            return Ok(Page::empty());
        }

        let before = match query.cursor.as_deref() {
            None => None,
            Some(cursor) => {
                let id = cursors::decode(cursor).and_then(|id| id.parse::<Uuid>().ok());
                Some(id.ok_or_else(|| StorageError::invalid_input("Invalid cursor."))?)
            }
        };
        let rows = self
            .read(
                (mailbox_id, query.clone(), terms, before, limit),
                |session, (mailbox_id, query, terms, before, limit)| {
                    Box::pin(async move {
                        let mut sql = SqlBuilder::new(stored::select_sql::<HeldMessage>("WHERE mailbox_id = "));
                        sql.bind(*mailbox_id)
                            .and_if("id < ", *before)
                            .and_if("received_at >= ", query.after)
                            .and_if("received_at < ", query.before);
                        for term in terms {
                            let pattern = format!("% {}%", text::escape_like(term));
                            sql.push(" AND ' ' || terms LIKE ").bind(pattern).push(" ESCAPE '\\'");
                        }

                        if let Some(from) = &query.from {
                            let pattern = format!("%{}%", text::escape_like(&text::normalize_name(from)));
                            sql.push(" AND from_address LIKE ").bind(pattern).push(" ESCAPE '\\'");
                        }

                        sql.push(" ORDER BY id DESC LIMIT ").bind(*limit + 1);
                        session.records(sql.sql(), sql.parameters(), HeldMessage::read).await
                    })
                },
            )
            .await?;
        Ok(Page::of_rows(rows, limit, |message| cursors::encode(&message.id.to_string())))
    }

    pub async fn held_body(&self, mailbox_id: Uuid, message_id: Uuid) -> Result<Option<MailBody>> {
        self.read((mailbox_id, message_id), |session, (mailbox_id, message_id)| {
            Box::pin(async move {
                let sql = "SELECT id, raw, object_key, size FROM mail_body WHERE mailbox_id = $1 AND id = \
                    (SELECT body_id FROM held_message WHERE mailbox_id = $1 AND id = $2)";
                let read = |row: &mut Row| {
                    let (id, raw) = (row.id()?, row.bytes()?);
                    Ok(MailBody { id, content: StoredBody::new(raw, row.opt_text()?), size: row.int()? })
                };
                session.record(sql, &values![*mailbox_id, *message_id], read).await
            })
        })
        .await
    }

    pub async fn forget_held_step(&self, mailbox_id: Uuid, now: OffsetDateTime) -> Result<bool> {
        let delete_after = self.shared.delete_objects_after(now);
        self.write((mailbox_id, delete_after), |session, (mailbox_id, delete_after)| {
            Box::pin(async move {
                let mailbox = OpenMailbox::open(session, *mailbox_id).await?;
                if mailbox.as_ref().is_some_and(|mailbox| mailbox.state.is_on_hold) {
                    return Ok(true);
                }

                drop(mailbox);
                let sql = "SELECT id, body_id FROM held_message WHERE mailbox_id = $1 ORDER BY id LIMIT $2";
                let read = |row: &mut Row| Ok((row.id()?, row.id()?));
                let held = session.records(sql, &values![*mailbox_id, UPKEEP_BATCH], read).await?;
                if held.is_empty() {
                    return Ok(true);
                }

                let (ids, body_ids): (Vec<Uuid>, Vec<Uuid>) = held.iter().copied().unzip();
                let unused = |sql: &mut SqlBuilder<'_>| {
                    sql.push("mailbox_id = ").bind(*mailbox_id).push(" AND id IN ").in_list(&body_ids);
                    sql.push(" AND reference_count <= 0");
                };
                let mut delete_held = SqlBuilder::new("DELETE FROM held_message WHERE mailbox_id = ");
                delete_held.bind(*mailbox_id).push(" AND id IN ").in_list(&ids);
                let mut delete_bodies = SqlBuilder::new("DELETE FROM mail_body WHERE ");
                unused(&mut delete_bodies);
                let mut statements: Vec<Statement<'_>> =
                    body_ids.iter().map(|id| Statement::new(RELEASE_BODY, values![*mailbox_id, *id])).collect();
                statements.extend([
                    delete_held.build(),
                    object_bodies::schedule_deletions(BodyKind::Mail, *delete_after, unused),
                    delete_bodies.build(),
                ]);
                session.execute_all(&statements).await?;
                Ok(false)
            })
        })
        .await
    }
}
