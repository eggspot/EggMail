use eggmail_core::ids;
use eggmail_storage::records::{MailRemoval, MailboxPermission};
use serde::Serialize;

use super::access::folders_of;
use super::folders::FolderAnswer;
use super::summaries::MessageSummary;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;

const DEFAULT_CHANGES: usize = 500;
const MAX_CHANGES: usize = 1000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangesAnswer {
    next_since: i64,
    has_more: bool,
    needs_resync: bool,
    folders: Vec<FolderAnswer>,
    messages: Vec<MessageSummary>,
    removals: Vec<RemovalAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RemovalAnswer {
    message_id: String,
    folder_id: String,
    was_moved: bool,
    change_sequence: i64,
}

impl From<MailRemoval> for RemovalAnswer {
    fn from(removal: MailRemoval) -> Self {
        Self {
            message_id: ids::compact(removal.message_id),
            folder_id: ids::compact(removal.folder_id),
            was_moved: removal.was_moved,
            change_sequence: removal.change_sequence,
        }
    }
}

pub async fn since(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let mut query = call.query();
    let since = query.number("since", 0, 0, i64::MAX as usize) as i64;
    let limit = query.number("limit", DEFAULT_CHANGES, 1, MAX_CHANGES);
    query.check()?;
    let changes = call.api.storage.mail.changes(open.mailbox.id, since, limit).await?;
    let folders = folders_of(&call.api, &open.mailbox).await?;
    answers::ok(&ChangesAnswer {
        next_since: changes.next_since,
        has_more: changes.has_more,
        needs_resync: changes.needs_resync,
        folders: folders.into_iter().map(FolderAnswer::from).collect(),
        messages: MessageSummary::of_all(&changes.messages, call.api.clock.now()),
        removals: changes.removals.into_iter().map(RemovalAnswer::from).collect(),
    })
}
