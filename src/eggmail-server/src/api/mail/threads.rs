use std::collections::{BTreeSet, HashMap};

use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{MailFolder, MailThread, MailThreadEntry, MailboxPermission};
use serde::Serialize;
use time::OffsetDateTime;

use super::access::folders_of;
use super::summaries::MessageSummary;
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::mailboxes::own_addresses::OwnAddresses;

const DEFAULT_PAGE_SIZE: usize = 50;
const MAX_PAGE_SIZE: usize = 200;
const SHOWN_PARTICIPANTS: usize = 5;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ThreadAnswer {
    id: String,
    folder_id: String,
    latest_at: String,
    message_count: i64,
    folder_message_count: i64,
    unseen_count: i64,
    participants: Vec<ParticipantAnswer>,
    is_flagged: bool,
    has_draft: bool,
    has_attachment: bool,
    keywords: Vec<String>,
    latest: MessageSummary,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
struct ParticipantAnswer {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    address: String,
    is_me: bool,
}

#[derive(Serialize)]
struct WholeThreadAnswer {
    id: String,
    messages: Vec<MessageSummary>,
}

pub async fn list(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let mut query = call.query();
    let folder_id = query.id("folderId");
    let (limit, cursor) = (query.number("limit", DEFAULT_PAGE_SIZE, 1, MAX_PAGE_SIZE), query.cursor());
    query.check()?;
    let folder_id = folder_id.ok_or_else(|| ApiError::invalid("folderId", "Name the folder to list."))?;
    let (store, mailbox_id) = (&call.api.storage.mail, open.mailbox.id);
    let page = store.threads(mailbox_id, folder_id, limit, cursor.as_deref()).await.map_err(ApiError::of_page)?;
    let ids: Vec<_> = page.items.iter().map(|thread| thread.id).collect();
    let mut entries: HashMap<_, Vec<MailThreadEntry>> = HashMap::with_capacity(ids.len());
    for entry in store.thread_entries(mailbox_id, folder_id, &ids).await? {
        entries.entry(entry.thread_id).or_default().push(entry);
    }

    let own = OwnAddresses::of(&call.api.storage.config, mailbox_id).await?;
    let now = call.api.clock.now();
    let to_answer = |thread: &MailThread| {
        thread_answer(thread, entries.get(&thread.id).map(Vec::as_slice).unwrap_or_default(), &own, now)
    };
    answers::ok(&Listing { items: page.items.iter().map(to_answer).collect(), next_cursor: page.next_cursor })
}

fn thread_answer(
    thread: &MailThread,
    entries: &[MailThreadEntry],
    own: &OwnAddresses,
    now: OffsetDateTime,
) -> ThreadAnswer {
    ThreadAnswer {
        id: ids::compact(thread.id),
        folder_id: ids::compact(thread.folder_id),
        latest_at: timestamps::iso_milliseconds(thread.latest_at),
        message_count: thread.message_count.max(entries.len() as i64),
        folder_message_count: thread.message_count,
        unseen_count: thread.unseen_count,
        participants: participants_of(entries, own),
        is_flagged: entries.iter().any(|entry| entry.is_flagged),
        has_draft: entries.iter().any(|entry| entry.is_draft),
        has_attachment: entries.iter().any(|entry| entry.has_attachment),
        keywords: keywords_of(entries),
        latest: MessageSummary::of(&thread.latest, now),
    }
}

fn keywords_of(entries: &[MailThreadEntry]) -> Vec<String> {
    let words: BTreeSet<&str> = entries.iter().flat_map(|entry| entry.keywords.split_whitespace()).collect();
    words.into_iter().map(str::to_owned).collect()
}

fn participants_of(entries: &[MailThreadEntry], own: &OwnAddresses) -> Vec<ParticipantAnswer> {
    let mut participants: Vec<ParticipantAnswer> = Vec::new();
    for entry in entries {
        let Some(address) = entry.from_address.as_ref().filter(|_| !entry.is_draft) else {
            continue;
        };
        if participants.iter().any(|known| known.address.eq_ignore_ascii_case(address)) {
            continue;
        }

        participants.push(ParticipantAnswer {
            name: entry.from_name.clone(),
            is_me: own.contains(address),
            address: address.clone(),
        });
        if participants.len() > SHOWN_PARTICIPANTS {
            participants.remove(1);
        }
    }

    participants
}

pub async fn show(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let unknown = || ApiError::not_found("Conversation not found.");
    let thread_id = call.path_id("threadId").ok_or_else(unknown)?;
    let mut query = call.query();
    let folder_id = query.id("folderId");
    query.check()?;
    let hides = |folder: &&MailFolder| folder.role.discards_mail() && folder_id != Some(folder.id);
    let folders = folders_of(&call.api, &open.mailbox).await?;
    let hidden: Vec<_> = folders.iter().filter(hides).map(|folder| folder.id).collect();
    let mut messages = call.api.storage.mail.thread_messages(open.mailbox.id, thread_id).await?;
    messages.retain(|message| !hidden.contains(&message.folder_id));
    if messages.is_empty() {
        return Err(unknown());
    }

    let messages = MessageSummary::of_all(&messages, call.api.clock.now());
    answers::ok(&WholeThreadAnswer { id: ids::compact(thread_id), messages })
}
