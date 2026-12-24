#[cfg(test)]
mod tests;

use uuid::Uuid;

use super::MAX_BATCH;
use super::message_rows::MessageRow;
use crate::engine::SqlBuilder;
use crate::stores::stored;

pub(super) const SAME_ID_IN_FOLDER: &str = "WHERE mailbox_id = $1 AND id IN (SELECT id FROM mail_message \
    WHERE mailbox_id = $1 AND message_id_header = $2 AND folder_id = $3) ORDER BY id LIMIT 1";
pub(super) const SAME_CONTENT: &str = "WHERE mailbox_id = $1 AND id IN (SELECT id FROM mail_message \
    WHERE mailbox_id = $1 AND body_id IN (SELECT id FROM mail_body WHERE mailbox_id = $1 AND digest = $2)) \
    ORDER BY id LIMIT 1";
pub(super) const SENT_COPY: &str = "WHERE mailbox_id = $1 AND id IN (SELECT id FROM mail_message \
    WHERE mailbox_id = $1 AND outbound_message_id = $2) ORDER BY id LIMIT 1";

pub(super) fn messages_by_id(mailbox_id: Uuid, message_ids: &[Uuid]) -> SqlBuilder<'static> {
    let mut sql = SqlBuilder::new(stored::select_sql::<MessageRow>("WHERE mailbox_id = "));
    sql.bind(mailbox_id).push(" AND id IN ").in_list(message_ids);
    sql
}

pub(super) fn threads_by_header_id<'a>(mailbox_id: Uuid, header_ids: &[&'a String]) -> SqlBuilder<'a> {
    let mut sql = SqlBuilder::new("SELECT id, message_id_header, thread_id FROM mail_message WHERE mailbox_id = ");
    sql.bind(mailbox_id).push(" AND message_id_header IN ").in_list(header_ids);
    sql
}

pub(super) fn ids_in_threads(mailbox_id: Uuid, folder_id: Uuid, thread_ids: &[Uuid]) -> SqlBuilder<'static> {
    let mut sql = SqlBuilder::new("SELECT id FROM mail_message WHERE mailbox_id = ");
    sql.bind(mailbox_id).and("folder_id = ", folder_id);
    sql.push(" AND id IN (SELECT id FROM mail_message WHERE mailbox_id = ").bind(mailbox_id);
    sql.push(" AND thread_id IN ").in_list(thread_ids);
    sql.push(") ORDER BY received_at, id LIMIT ").bind(MAX_BATCH + 1);
    sql
}
