use time::OffsetDateTime;
use uuid::Uuid;

use super::open_mailbox::{OpenMailbox, folders_of};
use super::upkeep::UPKEEP_BATCH;
use super::{MAX_FOLDER_NAME_LENGTH, MAX_FOLDERS, MailStore, name_key};
use crate::engine::{Row, Session, values};
use crate::error::{Result, StorageError};
use crate::records::{MailFolder, MailFolderEmptied, MailFolderResult, MailFolderRole, MailUpdate};
use crate::text;

const SEPARATOR: &str = "/";

pub fn normalize_folder_name(name: &str) -> Option<String> {
    let parts: Vec<&str> = name.split(SEPARATOR).map(str::trim).collect();
    let is_valid =
        text::is_storable(name) && parts.iter().all(|part| !part.is_empty() && !part.chars().any(char::is_control));
    let path = parts.join(SEPARATOR);
    (is_valid && path.chars().count() <= MAX_FOLDER_NAME_LENGTH).then_some(path)
}

impl MailStore {
    pub async fn folders(&self, mailbox_id: Uuid) -> Result<Vec<MailFolder>> {
        let folders = self.read(mailbox_id, |session, mailbox_id| Box::pin(folders_of(session, *mailbox_id))).await?;
        Ok(sorted(folders))
    }

    pub async fn create_folder(&self, mailbox_id: Uuid, name: &str, now: OffsetDateTime) -> Result<MailFolderResult> {
        self.write((mailbox_id, valid_name(name)?, now), |session, (mailbox_id, path, now)| {
            Box::pin(async move {
                let Some(mut mailbox) = OpenMailbox::open(session, *mailbox_id).await? else {
                    return Ok(MailFolderResult::NotFound);
                };
                if mailbox.folders.iter().any(|folder| name_key(&folder.name) == name_key(path)) {
                    return Ok(MailFolderResult::NameTaken);
                }

                if mailbox.folders.len() >= MAX_FOLDERS {
                    return Ok(MailFolderResult::TooMany);
                }

                let folder = mailbox.add_folder(MailFolderRole::None, path.clone(), *now).await?;
                mailbox.save(true).await?;
                Ok(MailFolderResult::Done(folder))
            })
        })
        .await
    }

    pub async fn rename_folder(&self, mailbox_id: Uuid, folder_id: Uuid, name: &str) -> Result<MailFolderResult> {
        self.write((mailbox_id, folder_id, valid_name(name)?), |session, (mailbox_id, folder_id, path)| {
            Box::pin(rename(session, *mailbox_id, *folder_id, path))
        })
        .await
    }

    pub async fn set_folder_subscribed(
        &self,
        mailbox_id: Uuid,
        folder_id: Uuid,
        is_subscribed: bool,
    ) -> Result<MailFolderResult> {
        self.write((mailbox_id, folder_id, is_subscribed), |session, (mailbox_id, folder_id, is_subscribed)| {
            Box::pin(async move {
                let Some(mut mailbox) = OpenMailbox::open(session, *mailbox_id).await? else {
                    return Ok(MailFolderResult::NotFound);
                };
                let Some(folder) = mailbox.folders.iter_mut().find(|folder| folder.id == *folder_id) else {
                    return Ok(MailFolderResult::NotFound);
                };
                folder.is_subscribed = *is_subscribed;
                let folder = folder.clone();
                mailbox.save(true).await?;
                Ok(MailFolderResult::Done(folder))
            })
        })
        .await
    }

    pub async fn delete_folder(
        &self,
        mailbox_id: Uuid,
        folder_id: Uuid,
        now: OffsetDateTime,
    ) -> Result<MailFolderResult> {
        loop {
            let folders = self.folders(mailbox_id).await?;
            let Some(folder) = folders.iter().find(|folder| folder.id == folder_id) else {
                return Ok(MailFolderResult::NotFound);
            };
            let trash = folders.iter().find(|folder| folder.role == MailFolderRole::Trash);
            let Some(trash) =
                trash.filter(|_| folder.role == MailFolderRole::None && !has_folders_below(&folders, folder))
            else {
                return Ok(MailFolderResult::Protected);
            };
            let left = self.first_messages(mailbox_id, folder_id, i64::MAX).await?;
            if !left.is_empty() {
                let to_trash = MailUpdate { move_to_folder_id: Some(trash.id), ..MailUpdate::default() };
                self.update(mailbox_id, &left, to_trash, now).await?;
                continue;
            }

            if self.remove_empty_folder(mailbox_id, folder_id).await? {
                return Ok(MailFolderResult::Done(folder.clone()));
            }
        }
    }

    pub async fn empty_folder(
        &self,
        mailbox_id: Uuid,
        folder_id: Uuid,
        max_messages: usize,
        now: OffsetDateTime,
    ) -> Result<MailFolderEmptied> {
        let folders = self.folders(mailbox_id).await?;
        let first_new_uid = folders.iter().find(|folder| folder.id == folder_id).map_or(0, |folder| folder.uid_next);
        let mut deleted = 0;
        loop {
            let ids = self.first_messages(mailbox_id, folder_id, first_new_uid).await?;
            if ids.is_empty() || deleted >= max_messages {
                return Ok(MailFolderEmptied { deleted, has_more: !ids.is_empty() });
            }

            self.delete(mailbox_id, &ids, now).await?;
            deleted += ids.len();
        }
    }

    async fn first_messages(&self, mailbox_id: Uuid, folder_id: Uuid, below_uid: i64) -> Result<Vec<Uuid>> {
        self.read((mailbox_id, folder_id, below_uid), |session, (mailbox_id, folder_id, below_uid)| {
            Box::pin(async move {
                let sql = "SELECT id FROM mail_message WHERE mailbox_id = $1 AND folder_id = $2 AND uid < $3 \
                    ORDER BY uid LIMIT $4";
                let parameters = values![*mailbox_id, *folder_id, *below_uid, UPKEEP_BATCH];
                session.records(sql, &parameters, Row::id).await
            })
        })
        .await
    }

    async fn remove_empty_folder(&self, mailbox_id: Uuid, folder_id: Uuid) -> Result<bool> {
        self.write((mailbox_id, folder_id), |session, (mailbox_id, folder_id)| {
            Box::pin(async move {
                let Some(mut mailbox) = OpenMailbox::open(session, *mailbox_id).await? else {
                    return Ok(true);
                };
                let sql = "DELETE FROM mail_folder WHERE mailbox_id = $1 AND id = $2 AND NOT EXISTS \
                    (SELECT 1 FROM mail_message WHERE mailbox_id = $1 AND folder_id = $2)";
                let is_known = mailbox.folders.iter().any(|folder| folder.id == *folder_id);
                let is_removed = mailbox.session.execute(sql, &values![*mailbox_id, *folder_id]).await? > 0;
                if is_removed {
                    mailbox.next_change();
                    mailbox.save(true).await?;
                }

                Ok(is_removed || !is_known)
            })
        })
        .await
    }
}

pub(super) fn sorted(mut folders: Vec<MailFolder>) -> Vec<MailFolder> {
    folders.sort_by_cached_key(|folder| {
        (folder.role == MailFolderRole::None, folder.role.number(), name_key(&folder.name))
    });
    folders
}

fn valid_name(name: &str) -> Result<String> {
    normalize_folder_name(name)
        .ok_or_else(|| StorageError::invalid_input("The folder name is empty, too long or has an empty part."))
}

fn prefix_below(folder: &MailFolder) -> String {
    format!("{}{SEPARATOR}", name_key(&folder.name))
}

fn has_folders_below(folders: &[MailFolder], folder: &MailFolder) -> bool {
    let prefix = prefix_below(folder);
    folders.iter().any(|other| name_key(&other.name).starts_with(&prefix))
}

async fn rename(session: &mut Session, mailbox_id: Uuid, folder_id: Uuid, path: &str) -> Result<MailFolderResult> {
    let Some(mut mailbox) = OpenMailbox::open(session, mailbox_id).await? else {
        return Ok(MailFolderResult::NotFound);
    };
    let Some(folder) = mailbox.folders.iter().find(|folder| folder.id == folder_id).cloned() else {
        return Ok(MailFolderResult::NotFound);
    };
    if folder.role != MailFolderRole::None {
        return Ok(MailFolderResult::Protected);
    }

    let below = prefix_below(&folder);
    let old_length = folder.name.chars().count();
    let is_renamed = |other: &MailFolder| {
        other.role == MailFolderRole::None && (other.id == folder_id || name_key(&other.name).starts_with(&below))
    };
    let new_name = |other: &MailFolder| -> String { path.chars().chain(other.name.chars().skip(old_length)).collect() };
    let others: Vec<String> =
        mailbox.folders.iter().filter(|other| !is_renamed(other)).map(|other| name_key(&other.name)).collect();
    let is_refused = mailbox
        .folders
        .iter()
        .filter(|other| is_renamed(other))
        .map(new_name)
        .any(|name| others.contains(&name_key(&name)) || name.chars().count() > MAX_FOLDER_NAME_LENGTH);
    if is_refused || name_key(path).starts_with(&below) {
        return Ok(MailFolderResult::NameTaken);
    }

    for position in 0..mailbox.folders.len() {
        if is_renamed(&mailbox.folders[position]) {
            let change_sequence = mailbox.next_change();
            let folder = &mut mailbox.folders[position];
            folder.name = new_name(folder);
            folder.change_sequence = change_sequence;
        }
    }

    let renamed = mailbox.folders.iter().find(|folder| folder.id == folder_id).cloned();
    mailbox.save(true).await?;
    Ok(renamed.map_or(MailFolderResult::NotFound, MailFolderResult::Done))
}
