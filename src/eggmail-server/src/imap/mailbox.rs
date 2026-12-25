use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::ids;
use eggmail_imap_server::{
    Access, CopiedMessage, FlagChange, FlagsChanged, Folder, FolderWatch, ImapMailbox, MailboxError, MessageDetails,
    MessageHeader, MessageState, NewMessage, Quota, SystemFlags, UidSelection,
};
use eggmail_mime::line_endings::{BareCr, to_crlf};
use eggmail_storage::records::{
    MailChangedMessage, MailDestination, MailDuplicateRule, MailFolderResult, MailFolderRole, MailHeaderBlock,
    MailMessageKind, MailStoreResult, MailUpdate, MailUpdateRefusal, Mailbox, MailboxPermission, MailboxStatus,
    NewMailMessage,
};
use eggmail_storage::stores::mail::{MAX_BATCH, MailStore, normalize_folder_name};
use uuid::Uuid;

use super::MailAccessServices;
use super::conversion::{
    details_of, folder_of, number, sequence, state_of_entry, state_of_message, stored_flags, stored_sequence,
    stored_uids,
};
use crate::error::ServerError;
use crate::mailboxes::mail_content::{MailContent, Placement};
use crate::mailboxes::watch::MailSubscription;
use crate::security::app_passwords::MailAccount;
use crate::stored_bodies::BodyUnavailable;

const MAX_KEYWORDS: usize = 50;
const MAX_KEYWORD_LENGTH: usize = 100;
const STORAGE_IS_MOVING: MailboxError =
    MailboxError::NotPossible("The mail cannot be changed right now: the server is moving its storage");
const TOO_MANY_KEYWORDS: MailboxError = MailboxError::LimitReached("A message can have 50 keywords at most");
const KEYWORD_TOO_LONG: MailboxError = MailboxError::LimitReached("A keyword can have 100 characters at most");
const TOO_MANY_FOLDERS: MailboxError = MailboxError::LimitReached("The mailbox has too many folders");
const BAD_FOLDER_NAME: MailboxError = MailboxError::NotPossible("A folder cannot have this name");
const PROTECTED_FOLDER: MailboxError = MailboxError::NotPossible("This folder cannot be renamed or deleted");

type Outcome<T> = std::result::Result<T, MailboxError>;

fn unavailable(error: impl Into<Box<dyn std::error::Error + Send + Sync>>) -> MailboxError {
    MailboxError::Unavailable(error.into())
}

pub struct MailboxChanges(MailSubscription);

impl FolderWatch for MailboxChanges {
    async fn changed(&mut self) -> bool {
        self.0.changed().await.is_some()
    }
}

pub struct OpenMailbox {
    services: Arc<MailAccessServices>,
    account: MailAccount,
}

impl OpenMailbox {
    pub(super) fn new(services: Arc<MailAccessServices>, account: MailAccount) -> Self {
        Self { services, account }
    }

    fn id(&self) -> Uuid {
        self.account.mailbox.id
    }

    fn store(&self) -> &MailStore {
        &self.services.storage.mail
    }

    fn store_to_change(&self) -> Outcome<&MailStore> {
        if self.services.mail_gate.is_open() { Ok(self.store()) } else { Err(STORAGE_IS_MOVING) }
    }

    async fn mailbox(&self) -> Outcome<Mailbox> {
        let mailbox = self.services.storage.config.mailbox(self.id()).await.map_err(unavailable)?;
        Ok(mailbox.unwrap_or_else(|| self.account.mailbox.clone()))
    }

    async fn limit_of(&self, mailbox: &Mailbox) -> Outcome<i64> {
        self.services.quotas.limit_of(mailbox).await.map_err(unavailable)
    }

    async fn check_keywords(&self, messages: &[Uuid], added: &[String]) -> Outcome<()> {
        if added.is_empty() {
            return Ok(());
        }

        if added.iter().any(|keyword| keyword.len() > MAX_KEYWORD_LENGTH) {
            return Err(KEYWORD_TOO_LONG);
        }

        for ids in messages.chunks(MAX_BATCH) {
            let has_too_many = |keywords: &str| {
                let is_new = |keyword: &&String| !keywords.split(' ').any(|known| known == keyword.as_str());
                let known = keywords.split(' ').filter(|keyword| !keyword.is_empty()).count();
                known + added.iter().filter(is_new).count() > MAX_KEYWORDS
            };
            let messages = self.store().messages(self.id(), ids).await.map_err(unavailable)?;
            if messages.iter().any(|message| has_too_many(&message.keywords)) {
                return Err(TOO_MANY_KEYWORDS);
            }
        }

        Ok(())
    }

    async fn undo_copies(&self, copies: &[MailChangedMessage]) {
        let ids: Vec<_> = copies.iter().map(|copy| copy.message.id).collect();
        for ids in ids.chunks(MAX_BATCH) {
            let _ = self.store().delete(self.id(), ids, self.services.clock.now()).await;
        }
    }
}

impl ImapMailbox for OpenMailbox {
    type Watch = MailboxChanges;

    async fn access(&self) -> Outcome<Access> {
        let account = self.services.app_passwords.still_open(&self.account).await.map_err(unavailable)?;
        Ok(match account {
            None => Access::Ended,
            Some(account) if account.mailbox.status != MailboxStatus::Active => Access::ReadOnly,
            Some(account) if account.permission.includes(MailboxPermission::Send) => Access::ReadWrite,
            Some(_) => Access::ReadOnly,
        })
    }

    async fn watch(&self) -> Outcome<MailboxChanges> {
        self.services.watch.subscribe(&[self.id()]).await.map(MailboxChanges).map_err(unavailable)
    }

    async fn quota(&self) -> Outcome<Quota> {
        let usage = self.store().usage(&[self.id()]).await.map_err(unavailable)?;
        Ok(Quota {
            used_bytes: usage.first().map_or(0, |usage| sequence(usage.used_bytes)),
            limit_bytes: Some(sequence(self.services.quotas.of(&self.mailbox().await?))),
        })
    }

    async fn folders(&self) -> Outcome<Vec<Folder>> {
        let mut folders = self.store().folders(self.id()).await.map_err(unavailable)?;
        if folders.is_empty() && self.services.mail_gate.is_open() {
            let (tenant_id, now) = (self.account.mailbox.tenant_id, self.services.clock.now());
            self.store().ensure_mailbox(tenant_id, self.id(), now).await.map_err(unavailable)?;
            folders = self.store().folders(self.id()).await.map_err(unavailable)?;
        }

        Ok(folders.into_iter().map(folder_of).collect())
    }

    async fn create_folder(&self, name: &str) -> Outcome<()> {
        let name = normalize_folder_name(name).ok_or(BAD_FOLDER_NAME)?;
        let created = self.store_to_change()?.create_folder(self.id(), &name, self.services.clock.now()).await;
        done(created.map_err(unavailable)?)
    }

    async fn rename_folder(&self, folder: Uuid, name: &str) -> Outcome<()> {
        let name = normalize_folder_name(name).ok_or(BAD_FOLDER_NAME)?;
        done(self.store_to_change()?.rename_folder(self.id(), folder, &name).await.map_err(unavailable)?)
    }

    async fn set_subscribed(&self, folder: Uuid, is_subscribed: bool) -> Outcome<()> {
        let changed = self.store_to_change()?.set_folder_subscribed(self.id(), folder, is_subscribed).await;
        done(changed.map_err(unavailable)?)
    }

    async fn delete_folder(&self, folder: Uuid) -> Outcome<()> {
        let deleted = self.store_to_change()?.delete_folder(self.id(), folder, self.services.clock.now()).await;
        done(deleted.map_err(unavailable)?)
    }

    async fn states(&self, folder: Uuid, uids: &UidSelection, changed_since: u64) -> Outcome<Vec<MessageState>> {
        let since = stored_sequence(changed_since);
        let entries = self.store().uids(self.id(), folder, &stored_uids(uids), since).await;
        Ok(entries.map_err(unavailable)?.iter().map(state_of_entry).collect())
    }

    async fn removed_uids(&self, folder: Uuid, since: u64) -> Outcome<Option<Vec<u32>>> {
        let removed = self.store().removed_uids(self.id(), folder, stored_sequence(since)).await;
        Ok(removed.map_err(unavailable)?.map(|uids| uids.into_iter().map(number).collect()))
    }

    async fn details(&self, folder: Uuid, uids: &UidSelection) -> Outcome<Vec<MessageDetails>> {
        let messages = self.store().folder_messages(self.id(), folder, &stored_uids(uids), 0, MAX_BATCH).await;
        let details = messages.map_err(unavailable)?.into_iter().map(details_of);
        details.collect::<std::result::Result<_, _>>().map_err(unavailable)
    }

    async fn headers(&self, folder: Uuid, uids: &UidSelection) -> Outcome<Vec<MessageHeader>> {
        let blocks = self.store().headers(self.id(), folder, &stored_uids(uids)).await.map_err(unavailable)?;
        let header = |block: MailHeaderBlock| MessageHeader {
            uid: number(block.uid),
            id: block.message_id,
            header: block.header,
        };
        Ok(blocks.into_iter().map(header).collect())
    }

    async fn content(&self, message: Uuid) -> Outcome<Option<Bytes>> {
        let Some(body) = self.store().body(self.id(), message).await.map_err(unavailable)? else {
            return Ok(None);
        };
        match self.services.bodies.read(body.content).await {
            Ok(content) => Ok(Some(content)),
            Err(BodyUnavailable::Missing) => Ok(None),
            Err(error @ BodyUnavailable::Unreachable) => Err(unavailable(error)),
        }
    }

    async fn uids_with_words(&self, folder: Uuid, words: &str) -> Outcome<Vec<u32>> {
        let uids = self.store().uids_with_text(self.id(), folder, words).await.map_err(unavailable)?;
        Ok(uids.into_iter().map(number).collect())
    }

    async fn change_flags(&self, messages: &[Uuid], change: &FlagChange) -> Outcome<FlagsChanged> {
        let store = self.store_to_change()?;
        let (set, add_keywords) = stored_flags(change.set, &change.add_keywords);
        let (clear, remove_keywords) = stored_flags(change.clear, &change.remove_keywords);
        self.check_keywords(messages, &add_keywords).await?;
        let update = MailUpdate {
            set,
            clear,
            add_keywords,
            remove_keywords,
            move_to_folder_id: None,
            received_at: None,
            unchanged_since: change.unchanged_since.map(stored_sequence),
        };
        let mut outcome = FlagsChanged::default();
        for ids in messages.chunks(MAX_BATCH) {
            let result = store.update(self.id(), ids, update.clone(), self.services.clock.now()).await;
            let result = result.map_err(unavailable)?;
            outcome.changed.extend(result.changed.iter().map(|changed| state_of_message(&changed.message)));
            outcome.modified_meanwhile.extend(result.skipped_as_modified);
        }

        outcome.changed.sort_unstable_by_key(|state| state.uid);
        Ok(outcome)
    }

    async fn copy(&self, messages: &[Uuid], to_folder: Uuid) -> Outcome<Vec<CopiedMessage>> {
        let store = self.store_to_change()?;
        let mailbox = self.mailbox().await?;
        let quota_bytes = Some(self.limit_of(&mailbox).await?);
        let mut copies: Vec<MailChangedMessage> = Vec::with_capacity(messages.len());
        for ids in messages.chunks(MAX_BATCH) {
            let copied = store.copy(self.id(), ids, to_folder, quota_bytes, self.services.clock.now()).await;
            let refusal = match copied {
                Ok(result) if result.refusal.is_none() => {
                    copies.extend(result.changed);
                    continue;
                }
                Ok(result) => refused(result.refusal),
                Err(error) => unavailable(error),
            };
            self.undo_copies(&copies).await;
            return Err(refusal);
        }

        let added_bytes = copies.iter().map(|copy| copy.message.size).sum();
        self.services.quotas.note_growth(&[(&mailbox, added_bytes)]).await;
        Ok(new_places(&copies))
    }

    async fn move_to(&self, messages: &[Uuid], to_folder: Uuid) -> Outcome<Vec<CopiedMessage>> {
        let store = self.store_to_change()?;
        let mut moved: Vec<MailChangedMessage> = Vec::with_capacity(messages.len());
        for ids in messages.chunks(MAX_BATCH) {
            let update = MailUpdate { move_to_folder_id: Some(to_folder), ..MailUpdate::default() };
            let result = store.update(self.id(), ids, update, self.services.clock.now()).await.map_err(unavailable)?;
            if result.refusal.is_some() {
                return Err(refused(result.refusal));
            }

            self.services.spam_lessons.learn_from_move(self.id(), &result.changed);
            moved.extend(result.changed);
        }

        Ok(new_places(&moved))
    }

    async fn delete(&self, messages: &[Uuid]) -> Outcome<()> {
        let store = self.store_to_change()?;
        for ids in messages.chunks(MAX_BATCH) {
            store.delete(self.id(), ids, self.services.clock.now()).await.map_err(unavailable)?;
        }

        Ok(())
    }

    async fn append(&self, folder: Uuid, message: NewMessage) -> Outcome<u32> {
        let store = self.store_to_change()?;
        let folders = store.folders(self.id()).await.map_err(unavailable)?;
        let role = folders.iter().find(|known| known.id == folder).ok_or(MailboxError::FolderNotFound)?.role;
        let (flags, keywords) = stored_flags(message.flags.system, &message.flags.keywords);
        if keywords.len() > MAX_KEYWORDS {
            return Err(TOO_MANY_KEYWORDS);
        }

        if keywords.iter().any(|keyword| keyword.len() > MAX_KEYWORD_LENGTH) {
            return Err(KEYWORD_TOO_LONG);
        }

        let (kind, duplicate_rule) = match role {
            MailFolderRole::Sent => (MailMessageKind::Sent, MailDuplicateRule::SameIdInFolder),
            MailFolderRole::Drafts if message.flags.system.contains(SystemFlags::DRAFT) => {
                (MailMessageKind::Draft, MailDuplicateRule::KeepBoth)
            }
            _ => (MailMessageKind::Imported, MailDuplicateRule::KeepBoth),
        };
        let read =
            move || MailContent::read(Bytes::from(to_crlf(&message.content, BareCr::ConvertToCrlf).into_owned()));
        let content = tokio::task::spawn_blocking(read).await.map_err(unavailable)?;
        let now = self.services.clock.now();
        let placement = Placement {
            destination: MailDestination::Folder(folder),
            kind,
            flags,
            received_at: message.received_at.unwrap_or(now),
        };
        let mailbox = self.mailbox().await?;
        let new = NewMailMessage {
            keywords,
            duplicate_rule,
            quota_bytes: Some(self.limit_of(&mailbox).await?),
            ..content.for_mailbox(ids::new_id_at(now), &mailbox, placement)
        };
        match self.services.writer.add(vec![new]).await.map_err(unavailable)?.pop() {
            Some(MailStoreResult::Stored(stored)) => {
                self.services.quotas.note_growth(&[(&mailbox, stored.size)]).await;
                Ok(number(stored.uid))
            }
            Some(MailStoreResult::Duplicate(known)) => Ok(number(known.uid)),
            Some(MailStoreResult::OverQuota) => Err(MailboxError::OverQuota),
            Some(MailStoreResult::FolderNotFound) => Err(MailboxError::FolderNotFound),
            None => Err(unavailable(ServerError::new("the store gave no answer for a message"))),
        }
    }
}

fn done(result: MailFolderResult) -> Outcome<()> {
    match result {
        MailFolderResult::Done(_) => Ok(()),
        MailFolderResult::NotFound => Err(MailboxError::FolderNotFound),
        MailFolderResult::NameTaken => Err(MailboxError::FolderExists),
        MailFolderResult::Protected => Err(PROTECTED_FOLDER),
        MailFolderResult::TooMany => Err(TOO_MANY_FOLDERS),
    }
}

fn refused(refusal: Option<MailUpdateRefusal>) -> MailboxError {
    match refusal {
        Some(MailUpdateRefusal::OverQuota) => MailboxError::OverQuota,
        Some(MailUpdateRefusal::FolderNotFound) | None => MailboxError::FolderNotFound,
    }
}

fn new_places(changed: &[MailChangedMessage]) -> Vec<CopiedMessage> {
    let mut places: Vec<_> = changed
        .iter()
        .map(|changed| CopiedMessage { from_uid: number(changed.previous_uid), to_uid: number(changed.message.uid) })
        .collect();
    places.sort_unstable_by_key(|place| place.from_uid);
    places
}
