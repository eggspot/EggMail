use eggmail_core::ids;
use eggmail_storage::records::{
    MailChangedMessage, MailFlags, MailFolder, MailFolderRole, MailLabel, MailUpdate, MailUpdateRefusal, Mailbox,
    MailboxPermission,
};
use eggmail_storage::stores::mail::MAX_BATCH;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::access::{folders_of, full};
use crate::api::Api;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::json::Id;

const MAX_THREADS: usize = 200;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateRequest {
    message_ids: Option<Vec<Id>>,
    threads: Option<ChosenThreads>,
    is_seen: Option<bool>,
    is_flagged: Option<bool>,
    move_to_folder_id: Option<Id>,
    add_label_ids: Option<Vec<Id>>,
    remove_label_ids: Option<Vec<Id>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteRequest {
    message_ids: Option<Vec<Id>>,
    threads: Option<ChosenThreads>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ChosenThreads {
    folder_id: Id,
    ids: Vec<Id>,
}

#[derive(Serialize)]
struct UpdateAnswer {
    changed: Vec<ChangedAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChangedAnswer {
    id: String,
    thread_id: String,
    folder_id: String,
    previous_folder_id: String,
    is_seen: bool,
    is_flagged: bool,
    keywords: Vec<String>,
    change_sequence: i64,
}

#[derive(Serialize)]
struct DeletedAnswer {
    deleted: usize,
}

impl ChangedAnswer {
    fn of(changed: &MailChangedMessage) -> Self {
        let message = &changed.message;
        Self {
            id: ids::compact(message.id),
            thread_id: ids::compact(message.thread_id),
            folder_id: ids::compact(message.folder_id),
            previous_folder_id: ids::compact(changed.previous_folder_id),
            is_seen: message.flags.contains(MailFlags::SEEN),
            is_flagged: message.flags.contains(MailFlags::FLAGGED),
            keywords: message.keywords.split_whitespace().map(str::to_owned).collect(),
            change_sequence: message.change_sequence,
        }
    }
}

pub async fn update(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let request = call.read::<UpdateRequest>().await?;
    let (mut set, mut clear) = (MailFlags::NONE, MailFlags::NONE);
    for (flag, is_set) in [(MailFlags::SEEN, request.is_seen), (MailFlags::FLAGGED, request.is_flagged)] {
        match is_set {
            Some(true) => set |= flag,
            Some(false) => clear |= flag,
            None => {}
        }
    }

    let move_to_folder_id = request.move_to_folder_id.map(|Id(id)| id);
    let labels = &call.api.storage.mail.labels(open.mailbox.id).await?;
    let add_keywords = keywords_of(labels, request.add_label_ids, "addLabelIds")?;
    let remove_keywords = keywords_of(labels, request.remove_label_ids, "removeLabelIds")?;
    let update = MailUpdate { set, clear, move_to_folder_id, add_keywords, remove_keywords, ..MailUpdate::default() };
    if update == MailUpdate::default() {
        return Err(ApiError::invalid(
            "$",
            "Send at least one of isSeen, isFlagged, moveToFolderId, addLabelIds or removeLabelIds.",
        ));
    }

    if let Some(folder_id) = move_to_folder_id {
        if is_timed(&call.api, &open.mailbox, folder_id).await? {
            let problem = "Mail comes into this folder with a time: use .../messages/snooze or .../schedule.";
            return Err(ApiError::invalid("moveToFolderId", problem));
        }
    }

    let ids = selected(&call.api, open.mailbox.id, request.message_ids, request.threads).await?;
    let changed = apply(&call.api, open.mailbox.id, &ids, update).await?;
    answers::ok(&UpdateAnswer { changed: changed.iter().map(ChangedAnswer::of).collect() })
}

pub async fn is_timed(api: &Api, mailbox: &Mailbox, folder_id: Uuid) -> Result<bool, ApiError> {
    let is_timed = |folder: &MailFolder| matches!(folder.role, MailFolderRole::Snoozed | MailFolderRole::Scheduled);
    Ok(folders_of(api, mailbox).await?.iter().any(|folder| folder.id == folder_id && is_timed(folder)))
}

fn keywords_of(labels: &[MailLabel], ids: Option<Vec<Id>>, field: &'static str) -> Result<Vec<String>, ApiError> {
    let keyword_of = |Id(id): Id| {
        let label = labels.iter().find(|label| label.id == id);
        label
            .map(|label| label.keyword.clone())
            .ok_or_else(|| ApiError::invalid(field, "The mailbox has no such label."))
    };
    ids.unwrap_or_default().into_iter().map(keyword_of).collect()
}

pub async fn apply(
    api: &Api,
    mailbox_id: Uuid,
    ids: &[Uuid],
    update: MailUpdate,
) -> Result<Vec<MailChangedMessage>, ApiError> {
    let result = api.storage.mail.update(mailbox_id, ids, update, api.clock.now()).await?;
    match result.refusal {
        Some(MailUpdateRefusal::FolderNotFound) => {
            return Err(ApiError::invalid("moveToFolderId", "The mailbox has no such folder."));
        }
        Some(MailUpdateRefusal::OverQuota) => return Err(full()),
        None => {}
    }

    api.spam_lessons.learn_from_move(mailbox_id, &result.changed);
    Ok(result.changed)
}

pub async fn delete(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let request = call.read::<DeleteRequest>().await?;
    let ids = selected(&call.api, open.mailbox.id, request.message_ids, request.threads).await?;
    let store = &call.api.storage.mail;
    let may_go = |role: MailFolderRole| role.discards_mail() || role == MailFolderRole::Drafts;
    let folders = folders_of(&call.api, &open.mailbox).await?;
    let deletable: Vec<_> = folders.iter().filter(|folder| may_go(folder.role)).map(|folder| folder.id).collect();
    let messages = store.messages(open.mailbox.id, &ids).await?;
    if messages.iter().any(|message| !deletable.contains(&message.folder_id)) {
        let detail = "Only mail in Trash, Spam or Drafts can be deleted for good. Move the rest to Trash first.";
        return Err(ApiError::conflict(detail).reason("not_in_trash"));
    }

    let removed = store.delete(open.mailbox.id, &ids, call.api.clock.now()).await?;
    answers::ok(&DeletedAnswer { deleted: removed.len() })
}

pub async fn selected(
    api: &Api,
    mailbox_id: Uuid,
    message_ids: Option<Vec<Id>>,
    threads: Option<ChosenThreads>,
) -> Result<Vec<Uuid>, ApiError> {
    match (message_ids, threads) {
        (Some(chosen), None) => {
            let mut ids: Vec<_> = chosen.into_iter().map(|Id(id)| id).collect();
            ids.sort_unstable();
            ids.dedup();
            check_count(ids.len(), MAX_BATCH, "messageIds")?;
            Ok(ids)
        }
        (None, Some(ChosenThreads { folder_id: Id(folder_id), ids })) => {
            check_count(ids.len(), MAX_THREADS, "threads.ids")?;
            let threads: Vec<_> = ids.into_iter().map(|Id(id)| id).collect();
            let messages = api.storage.mail.messages_of_threads(mailbox_id, folder_id, &threads).await?;
            if messages.len() > MAX_BATCH {
                let problem = format!("These conversations hold more than {MAX_BATCH} messages. Name fewer at once.");
                return Err(ApiError::invalid("threads.ids", problem));
            }

            Ok(messages)
        }
        _ => Err(ApiError::invalid("messageIds", "Name either messageIds or threads.")),
    }
}

fn check_count(count: usize, max: usize, field: &'static str) -> Result<(), ApiError> {
    if (1..=max).contains(&count) { Ok(()) } else { Err(ApiError::invalid(field, format!("Name 1 to {max} ids."))) }
}
