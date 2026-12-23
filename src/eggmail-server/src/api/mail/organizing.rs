use std::collections::HashMap;
use std::sync::Arc;

use eggmail_core::ids;
use eggmail_storage::records::{
    MailChangedMessage, MailFlags, MailFolderRole, MailMessageKind, MailUpdate, MailUpdateRefusal, MailboxPermission,
};
use eggmail_storage::stores::mail::MAX_BATCH;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::access::{folders_of, full};
use super::messages::raw_of;
use crate::api::Api;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::json::Id;
use crate::spam_filter::{Lesson, SpamFilter};

const MAX_THREADS: usize = 200;
const MAX_LESSONS: usize = 50;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct UpdateRequest {
    message_ids: Option<Vec<Id>>,
    threads: Option<ChosenThreads>,
    is_seen: Option<bool>,
    is_flagged: Option<bool>,
    move_to_folder_id: Option<Id>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct DeleteRequest {
    message_ids: Option<Vec<Id>>,
    threads: Option<ChosenThreads>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChosenThreads {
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
    let update = MailUpdate { set, clear, move_to_folder_id, ..MailUpdate::default() };
    if update == MailUpdate::default() {
        return Err(ApiError::invalid("$", "Send at least one of isSeen, isFlagged or moveToFolderId."));
    }

    let ids = selected(&call.api, open.mailbox.id, request.message_ids, request.threads).await?;
    let result = call.api.storage.mail.update(open.mailbox.id, &ids, update, call.api.clock.now()).await?;
    match result.refusal {
        Some(MailUpdateRefusal::FolderNotFound) => {
            return Err(ApiError::invalid("moveToFolderId", "The mailbox has no such folder."));
        }
        Some(MailUpdateRefusal::OverQuota) => return Err(full()),
        None => {}
    }

    let learning_filter = call.api.spam_filter.as_ref().filter(|filter| filter.learns());
    if let Some(filter) = learning_filter.filter(|_| move_to_folder_id.is_some()) {
        let folders = folders_of(&call.api, &open.mailbox).await?;
        let roles = folders.iter().map(|folder| (folder.id, folder.role)).collect();
        let lessons = lessons_of(&result.changed, &roles);
        tokio::spawn(teach(Arc::clone(&call.api), Arc::clone(filter), open.mailbox.id, lessons));
    }

    answers::ok(&UpdateAnswer { changed: result.changed.iter().map(ChangedAnswer::of).collect() })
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

async fn selected(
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

fn lessons_of(changed: &[MailChangedMessage], roles: &HashMap<Uuid, MailFolderRole>) -> Vec<(Uuid, Lesson)> {
    let role_of = |folder_id: Uuid| roles.get(&folder_id).copied().unwrap_or(MailFolderRole::None);
    let lesson_of = |changed: &MailChangedMessage| {
        let message = &changed.message;
        match (role_of(changed.previous_folder_id), role_of(message.folder_id)) {
            _ if message.kind != MailMessageKind::Received => None,
            (MailFolderRole::Spam, MailFolderRole::Spam | MailFolderRole::Trash) => None,
            (_, MailFolderRole::Spam) => Some((message.id, Lesson::Spam)),
            (MailFolderRole::Spam, _) => Some((message.id, Lesson::Ham)),
            _ => None,
        }
    };
    changed.iter().filter_map(lesson_of).take(MAX_LESSONS).collect()
}

async fn teach(api: Arc<Api>, filter: Arc<SpamFilter>, mailbox_id: Uuid, lessons: Vec<(Uuid, Lesson)>) {
    for (message_id, lesson) in lessons {
        if let Ok(Some(raw)) = raw_of(&api, mailbox_id, message_id).await {
            filter.learn(lesson, raw).await;
        }
    }
}
