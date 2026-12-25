use std::sync::Arc;

use time::OffsetDateTime;
use uuid::Uuid;

use super::message_rows::{self, MessageRow};
use super::messages;
use super::open_mailbox::OpenMailbox;
use super::{MAX_BATCH, MailStore, holds, lookups};
use crate::engine::{Row, Session, values};
use crate::error::Result;
use crate::instants;
use crate::records::MailMessage;
use crate::rules::statistics as periods;
use crate::stores::stored;

pub(super) const UPKEEP_BATCH: usize = 200;

pub(crate) type DeliveryChange = Arc<dyn Fn(Option<&str>) -> String + Send + Sync>;

const PURGED_IN_BATCHES: [(&str, &str); 5] = [
    ("mail_removal", "mailbox_id, folder_id, uid"),
    ("mail_contact", "mailbox_id, address"),
    ("mail_upload", "mailbox_id, id"),
    ("mail_approval", "mailbox_id, id"),
    ("auto_reply_sent", "mailbox_id, address"),
];

const OF_THE_MAILBOX: [&str; 8] = [
    "mail_rule",
    "mailbox_preference",
    "mail_label",
    "mail_template",
    "mail_timer",
    "mail_folder_thread",
    "mail_folder",
    "mail_state",
];

impl MailStore {
    pub async fn set_delivery(
        &self,
        mailbox_id: Uuid,
        outbound_message_id: Uuid,
        change: DeliveryChange,
    ) -> Result<Option<MailMessage>> {
        self.write((mailbox_id, outbound_message_id, change), |session, (mailbox_id, outbound_message_id, change)| {
            Box::pin(async move {
                let Some(mut mailbox) = OpenMailbox::open(session, *mailbox_id).await? else {
                    return Ok(None);
                };
                let parameters = values![*mailbox_id, *outbound_message_id];
                let row = stored::select_one::<MessageRow>(mailbox.session, lookups::SENT_COPY, &parameters).await?;
                let Some(row) = row else {
                    return Ok(None);
                };
                let delivery_json = change(row.message.delivery_json.as_deref());
                let change_sequence = mailbox.next_change();
                let sql = "UPDATE mail_message SET delivery_json = $3, change_sequence = $4 \
                    WHERE mailbox_id = $1 AND id = $2";
                let changed = values![*mailbox_id, row.message.id, &delivery_json, change_sequence];
                mailbox.session.execute(sql, &changed).await?;
                mailbox.save(true).await?;
                Ok(Some(MailMessage { delivery_json: Some(delivery_json), change_sequence, ..row.message }))
            })
        })
        .await
    }

    pub async fn try_count_send(
        &self,
        mailbox_id: Uuid,
        recipients: i64,
        daily_limit: Option<i64>,
        now: OffsetDateTime,
    ) -> Result<bool> {
        let input = (mailbox_id, recipients, daily_limit, now);
        self.write(input, |session, (mailbox_id, recipients, daily_limit, now)| {
            Box::pin(async move {
                let Some(mut mailbox) = OpenMailbox::open(session, *mailbox_id).await? else {
                    return Ok(false);
                };
                let today = instants::day_number(*now);
                let sent_today = if mailbox.state.send_day == today { mailbox.state.send_count } else { 0 };
                if daily_limit.is_some_and(|limit| sent_today + recipients > limit) {
                    return Ok(false);
                }

                mailbox.state.send_day = today;
                mailbox.state.send_count = sent_today + recipients;
                mailbox.save(true).await?;
                Ok(true)
            })
        })
        .await
    }

    pub async fn purge_mailbox_step(&self, mailbox_id: Uuid, now: OffsetDateTime) -> Result<bool> {
        let delete_after = self.shared.delete_objects_after(now);
        self.write((mailbox_id, now, delete_after), |session, (mailbox_id, now, delete_after)| {
            Box::pin(purge_step(session, *mailbox_id, *now, *delete_after))
        })
        .await
    }

    pub async fn delete_older_than(
        &self,
        mailbox_id: Uuid,
        before: OffsetDateTime,
        only_discarded: bool,
        now: OffsetDateTime,
    ) -> Result<u64> {
        let mut total = 0;
        loop {
            let ids = self
                .read((mailbox_id, before, only_discarded), |session, (mailbox_id, before, only_discarded)| {
                    Box::pin(async move {
                        let condition = if *only_discarded { "discarded_at < $2" } else { "received_at < $2" };
                        let sql = format!(
                            "SELECT id FROM mail_message WHERE mailbox_id = $1 AND {condition} AND draft = $3 \
                             ORDER BY id LIMIT $4"
                        );
                        session.records(&sql, &values![*mailbox_id, *before, false, UPKEEP_BATCH], Row::id).await
                    })
                })
                .await?;
            if ids.is_empty() {
                return Ok(total);
            }

            self.delete(mailbox_id, &ids, now).await?;
            total += ids.len() as u64;
        }
    }

    pub(crate) async fn remove_expired(&self, now: OffsetDateTime) -> Result<u64> {
        let options = &self.shared.options.mail;
        let mut total = self.delete_older("mail_upload", "mailbox_id, id", "expires_at <= $1", now).await?;
        if let Some(discarded_before) = periods::instant_cutoff(now, options.discarded_days) {
            total += self.empty_discarded(discarded_before, now).await?;
        }

        if let Some(removed_before) = periods::instant_cutoff(now, options.removal_days) {
            total += self.forget_removals(removed_before).await?;
        }

        if let Some(active_before) = periods::instant_cutoff(now, options.activity_days) {
            let keys = "agent_connection_id, id";
            total += self.delete_older("agent_activity", keys, "at < $1", active_before).await?;
            total += self.delete_older("mail_approval", "mailbox_id, id", "decided_at < $1", active_before).await?;
        }

        Ok(total)
    }

    async fn delete_older(
        &self,
        table: &'static str,
        keys: &'static str,
        condition: &'static str,
        cutoff: OffsetDateTime,
    ) -> Result<u64> {
        let mut total = 0;
        loop {
            let deleted = self
                .write(cutoff, move |session, cutoff| {
                    Box::pin(async move {
                        let sql = format!(
                            "DELETE FROM {table} WHERE ({keys}) IN \
                             (SELECT {keys} FROM {table} WHERE {condition} LIMIT $2)"
                        );
                        session.execute(&sql, &values![*cutoff, MAX_BATCH]).await
                    })
                })
                .await?;
            total += deleted;
            if deleted < MAX_BATCH as u64 {
                return Ok(total);
            }
        }
    }

    async fn empty_discarded(&self, before: OffsetDateTime, now: OffsetDateTime) -> Result<u64> {
        let delete_after = self.shared.delete_objects_after(now);
        let mut total = 0;
        loop {
            let next = self
                .read(before, |session, before| {
                    Box::pin(async move {
                        let sql = "SELECT mailbox_id FROM mail_message WHERE discarded_at IS NOT NULL \
                            AND discarded_at < $1 ORDER BY discarded_at LIMIT 1";
                        session.record(sql, &values![*before], Row::id).await
                    })
                })
                .await?;
            let Some(mailbox_id) = next else {
                return Ok(total);
            };
            let input = (mailbox_id, before, now, delete_after);
            let removed = self
                .write(input, |session, (mailbox_id, before, now, delete_after)| {
                    Box::pin(empty_discarded_of(session, *mailbox_id, *before, *now, *delete_after))
                })
                .await?;
            if removed == 0 {
                return Ok(total);
            }

            total += removed;
        }
    }

    async fn forget_removals(&self, before: OffsetDateTime) -> Result<u64> {
        let mut total = 0;
        loop {
            let next = self
                .read(before, |session, before| {
                    Box::pin(async move {
                        let sql =
                            "SELECT mailbox_id FROM mail_removal WHERE removed_at < $1 ORDER BY removed_at LIMIT 1";
                        session.record(sql, &values![*before], Row::id).await
                    })
                })
                .await?;
            let Some(mailbox_id) = next else {
                return Ok(total);
            };
            let forgotten = self
                .write((mailbox_id, before), |session, (mailbox_id, before)| {
                    Box::pin(forget_removals_of(session, *mailbox_id, *before))
                })
                .await?;
            if forgotten == 0 {
                return Ok(total);
            }

            total += forgotten;
        }
    }
}

async fn purge_step(
    session: &mut Session,
    mailbox_id: Uuid,
    now: OffsetDateTime,
    delete_after: OffsetDateTime,
) -> Result<bool> {
    let Some(mut mailbox) = OpenMailbox::open(session, mailbox_id).await? else {
        return Ok(true);
    };
    let rest = "WHERE mailbox_id = $1 ORDER BY id LIMIT $2";
    let rows: Vec<MessageRow> = stored::select(mailbox.session, rest, &values![mailbox_id, UPKEEP_BATCH]).await?;
    if !rows.is_empty() {
        messages::remove(&mut mailbox, &rows, now, delete_after).await?;
        mailbox.save(true).await?;
        return Ok(false);
    }

    if !holds::forget_some(mailbox.session, mailbox_id, delete_after).await? {
        return Ok(false);
    }

    let mut deleted = 0;
    for (table, keys) in PURGED_IN_BATCHES {
        let sql = format!(
            "DELETE FROM {table} WHERE ({keys}) IN (SELECT {keys} FROM {table} WHERE mailbox_id = $1 LIMIT $2)"
        );
        deleted += mailbox.session.execute(&sql, &values![mailbox_id, MAX_BATCH]).await?;
    }

    if deleted > 0 {
        return Ok(false);
    }

    for table in OF_THE_MAILBOX {
        let sql = format!("DELETE FROM {table} WHERE mailbox_id = $1");
        mailbox.session.execute(&sql, &values![mailbox_id]).await?;
    }

    Ok(true)
}

async fn empty_discarded_of(
    session: &mut Session,
    mailbox_id: Uuid,
    before: OffsetDateTime,
    now: OffsetDateTime,
    delete_after: OffsetDateTime,
) -> Result<u64> {
    let Some(mut mailbox) = OpenMailbox::open(session, mailbox_id).await? else {
        return Ok(0);
    };
    let sql = "SELECT id FROM mail_message WHERE mailbox_id = $1 AND discarded_at IS NOT NULL AND discarded_at < $2 \
        ORDER BY discarded_at LIMIT $3";
    let ids = mailbox.session.records(sql, &values![mailbox_id, before, UPKEEP_BATCH], Row::id).await?;
    let rows = message_rows::load(mailbox.session, mailbox_id, &ids).await?;
    let removed = messages::remove(&mut mailbox, &rows, now, delete_after).await?;
    mailbox.save(true).await?;
    Ok(removed.len() as u64)
}

async fn forget_removals_of(session: &mut Session, mailbox_id: Uuid, before: OffsetDateTime) -> Result<u64> {
    let mailbox = OpenMailbox::open(session, mailbox_id).await?;
    let Some(mut mailbox) = mailbox else {
        let sql = "DELETE FROM mail_removal WHERE mailbox_id = $1";
        return session.execute(sql, &values![mailbox_id]).await;
    };
    let newest = "SELECT MAX(change_sequence) FROM (SELECT change_sequence FROM mail_removal WHERE mailbox_id = $1 \
        AND removed_at < $2 ORDER BY change_sequence LIMIT $3) oldest";
    let newest = mailbox.session.record(newest, &values![mailbox_id, before, MAX_BATCH], Row::opt_int).await?;
    let Some(newest) = newest.flatten() else {
        return Ok(0);
    };
    let sql = "DELETE FROM mail_removal WHERE mailbox_id = $1 AND change_sequence <= $2";
    let forgotten = mailbox.session.execute(sql, &values![mailbox_id, newest]).await?;
    mailbox.state.oldest_change = mailbox.state.oldest_change.max(newest);
    mailbox.save(true).await?;
    Ok(forgotten)
}
