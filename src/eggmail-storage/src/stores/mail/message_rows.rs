use time::OffsetDateTime;
use uuid::Uuid;

use super::{lookups, random_bits};
use crate::engine::{Row, Session, Statement, Value, values};
use crate::error::Result;
use crate::records::{MailFlags, MailMessage};
use crate::stores::stored::Stored;

const CHANGE: &str = "UPDATE mail_message SET folder_id = $3, uid = $4, change_sequence = $5, added_sequence = $6, \
    discarded_at = $7, seen = $8, flagged = $9, answered = $10, forwarded = $11, draft = $12, deleted = $13, \
    keywords = $14, received_at = $15 WHERE mailbox_id = $1 AND id = $2";

#[derive(Debug, Clone, PartialEq)]
pub(super) struct MessageRow {
    pub(super) message: MailMessage,
    pub(super) body_id: Uuid,
    pub(super) discarded_at: Option<OffsetDateTime>,
}

impl MessageRow {
    pub(super) fn is_unseen(&self) -> bool {
        !self.message.flags.contains(MailFlags::SEEN)
    }

    pub(super) fn change(&self) -> Statement<'_> {
        let message = &self.message;
        let mut parameters: Vec<Value<'_>> = values![
            message.mailbox_id,
            message.id,
            message.folder_id,
            message.uid,
            message.change_sequence,
            message.added_sequence,
            self.discarded_at,
        ]
        .into();
        parameters.extend(columns_of_flags(message.flags));
        parameters.push(Value::from(&message.keywords));
        parameters.push(Value::from(message.received_at));
        Statement::new(CHANGE, parameters)
    }
}

impl Stored for MessageRow {
    const TABLE: &'static str = "mail_message";
    const KEY: &'static [&'static str] = &["mailbox_id", "id"];
    const COLUMNS: &'static [&'static str] = &[
        "mailbox_id",
        "id",
        "thread_id",
        "folder_id",
        "uid",
        "change_sequence",
        "added_sequence",
        "kind",
        "received_at",
        "sent_at",
        "message_id_header",
        "in_reply_to",
        "reference_ids",
        "subject",
        "from_name",
        "from_address",
        "addresses_json",
        "snippet",
        "size",
        "seen",
        "flagged",
        "answered",
        "forwarded",
        "draft",
        "deleted",
        "keywords",
        "attachment_count",
        "structure_json",
        "verdict_json",
        "outbound_message_id",
        "delivery_json",
        "body_id",
        "discarded_at",
        "search_key",
    ];

    fn values(&self) -> Vec<Value<'_>> {
        let message = &self.message;
        let mut values: Vec<Value<'_>> = values![
            message.mailbox_id,
            message.id,
            message.thread_id,
            message.folder_id,
            message.uid,
            message.change_sequence,
            message.added_sequence,
            message.kind,
            message.received_at,
            message.sent_at,
            &message.message_id_header,
            &message.in_reply_to,
            &message.reference_ids,
            &message.subject,
            &message.from_name,
            &message.from_address,
            &message.addresses_json,
            &message.snippet,
            message.size,
        ]
        .into();
        values.extend(columns_of_flags(message.flags));
        values.extend(values![
            &message.keywords,
            message.attachment_count,
            &message.structure_json,
            &message.verdict_json,
            message.outbound_message_id,
            &message.delivery_json,
            self.body_id,
            self.discarded_at,
            random_bits(message.id),
        ]);
        values
    }

    fn read(row: &mut Row) -> Result<Self> {
        let message = MailMessage {
            mailbox_id: row.id()?,
            id: row.id()?,
            thread_id: row.id()?,
            folder_id: row.id()?,
            uid: row.int()?,
            change_sequence: row.int()?,
            added_sequence: row.int()?,
            kind: row.kind()?,
            received_at: row.time()?,
            sent_at: row.opt_time()?,
            message_id_header: row.opt_text()?,
            in_reply_to: row.opt_text()?,
            reference_ids: row.opt_text()?,
            subject: row.opt_text()?,
            from_name: row.opt_text()?,
            from_address: row.opt_text()?,
            addresses_json: row.text()?,
            snippet: row.text()?,
            size: row.int()?,
            flags: read_flags(row)?,
            keywords: row.text()?,
            attachment_count: row.int()?,
            structure_json: row.text()?,
            verdict_json: row.opt_text()?,
            outbound_message_id: row.opt_id()?,
            delivery_json: row.opt_text()?,
        };
        let row = Self { message, body_id: row.id()?, discarded_at: row.opt_time()? };
        Ok(row)
    }
}

pub(super) fn read_flags(row: &mut Row) -> Result<MailFlags> {
    let mut flags = MailFlags::NONE;
    for flag in MailFlags::ALL {
        if row.flag()? {
            flags |= flag;
        }
    }

    Ok(flags)
}

pub(super) async fn load(session: &mut Session, mailbox_id: Uuid, message_ids: &[Uuid]) -> Result<Vec<MessageRow>> {
    let sql = lookups::messages_by_id(mailbox_id, message_ids);
    let mut rows = session.records(sql.sql(), sql.parameters(), MessageRow::read).await?;
    rows.sort_unstable_by_key(|row| (row.message.folder_id, row.message.uid));
    Ok(rows)
}

pub(super) fn join_keywords<'a>(keywords: impl Iterator<Item = &'a str>) -> String {
    let mut kept: Vec<String> =
        keywords.map(str::to_lowercase).filter(|keyword| !keyword.is_empty() && !keyword.contains(' ')).collect();
    kept.sort_unstable();
    kept.dedup();
    kept.join(" ")
}

fn columns_of_flags<'a>(flags: MailFlags) -> impl Iterator<Item = Value<'a>> {
    MailFlags::ALL.into_iter().map(move |flag| Value::from(flags.contains(flag)))
}
