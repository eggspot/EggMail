use eggmail_core::ids;
use eggmail_storage::records::{MailFolder, MailFolderResult, MailFolderRole, MailboxPermission};
use eggmail_storage::{StorageError, StorageErrorKind};
use serde::{Deserialize, Serialize};

use super::access::folders_of;
use crate::api::BASE_PATH;
use crate::api::answers::{self, Answer, Listing};
use crate::api::call::Call;
use crate::api::errors::ApiError;

const EMPTIED_IN_ONE_CALL: usize = 10_000;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderAnswer {
    id: String,
    role: Option<&'static str>,
    name: String,
    message_count: i64,
    unseen_count: i64,
    change_sequence: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct EmptiedAnswer {
    deleted: usize,
    has_more: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct FolderRequest {
    name: Option<String>,
}

impl From<MailFolder> for FolderAnswer {
    fn from(folder: MailFolder) -> Self {
        Self {
            id: ids::compact(folder.id),
            role: Some(folder.role).filter(|role| *role != MailFolderRole::None).map(MailFolderRole::name),
            name: folder.name,
            message_count: folder.message_count,
            unseen_count: folder.unseen_count,
            change_sequence: folder.change_sequence,
        }
    }
}

pub async fn list(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Read).await?;
    let folders = folders_of(&call.api, &open.mailbox).await?;
    let items: Vec<FolderAnswer> = folders.into_iter().map(FolderAnswer::from).collect();
    answers::ok(&Listing { items, next_cursor: None })
}

pub async fn create(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let request = call.read::<FolderRequest>().await?;
    folders_of(&call.api, &open.mailbox).await?;
    let (store, now) = (&call.api.storage.mail, call.api.clock.now());
    let created = store.create_folder(open.mailbox.id, &request.name.unwrap_or_default(), now).await;
    let folder = FolderAnswer::from(done(created)?);
    let mailbox_id = ids::compact(open.mailbox.id);
    answers::created(&format!("{BASE_PATH}/mail/mailboxes/{mailbox_id}/folders/{}", folder.id), &folder)
}

pub async fn rename(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let folder_id = call.path_id("folderId").ok_or_else(unknown_folder)?;
    let request = call.read::<FolderRequest>().await?;
    let name = request.name.unwrap_or_default();
    let renamed = call.api.storage.mail.rename_folder(open.mailbox.id, folder_id, &name).await;
    answers::ok(&FolderAnswer::from(done(renamed)?))
}

pub async fn remove(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let folder_id = call.path_id("folderId").ok_or_else(unknown_folder)?;
    done(call.api.storage.mail.delete_folder(open.mailbox.id, folder_id, call.api.clock.now()).await)?;
    answers::no_content()
}

pub async fn empty(call: Call) -> Answer {
    let open = call.mailbox(MailboxPermission::Send).await?;
    let folder_id = call.path_id("folderId").ok_or_else(unknown_folder)?;
    let folders = folders_of(&call.api, &open.mailbox).await?;
    let folder = folders.iter().find(|folder| folder.id == folder_id).ok_or_else(unknown_folder)?;
    if !folder.role.discards_mail() {
        let detail = "Only Trash and Spam can be emptied. Move the mail to Trash first.";
        return Err(ApiError::conflict(detail).reason("not_trash_or_spam"));
    }

    let (store, now) = (&call.api.storage.mail, call.api.clock.now());
    let emptied = store.empty_folder(open.mailbox.id, folder_id, EMPTIED_IN_ONE_CALL, now).await?;
    answers::ok(&EmptiedAnswer { deleted: emptied.deleted, has_more: emptied.has_more })
}

fn done(result: Result<MailFolderResult, StorageError>) -> Result<MailFolder, ApiError> {
    let result = result.map_err(|error| match error.kind() {
        StorageErrorKind::InvalidInput => {
            ApiError::invalid("name", "Use 1 to 255 characters, with a / between a folder and the folder inside it.")
        }
        _ => error.into(),
    })?;
    match result {
        MailFolderResult::Done(folder) => Ok(folder),
        MailFolderResult::NotFound => Err(unknown_folder()),
        MailFolderResult::NameTaken => {
            Err(ApiError::conflict("The mailbox already has a folder with this name.").reason("name_taken"))
        }
        MailFolderResult::Protected => {
            let detail = "A standard folder, or a folder with other folders inside it, cannot be changed like this.";
            Err(ApiError::conflict(detail).reason("protected_folder"))
        }
        MailFolderResult::TooMany => {
            Err(ApiError::conflict("The mailbox has as many folders as it can have.").reason("too_many_folders"))
        }
    }
}

fn unknown_folder() -> ApiError {
    ApiError::not_found("Folder not found.")
}
