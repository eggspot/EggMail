#[cfg(test)]
mod tests;

use std::collections::HashMap;

use bytes::Bytes;
use eggmail_core::log::LogLevel;
use eggmail_import::{ImapError, ImapSource, MessageDetails};
use eggmail_mime::{HeaderId, HeaderList};
use eggmail_storage::records::{MailImport, MailStoreResult, Mailbox};

use super::folder_plan;
use super::places::{Place, Places};
use super::problem::{Halt, ImportProblem};
use super::progress::ImportProgress;
use super::storing::FoundMail;
use super::{Imports, LEASE, LOG_SOURCE, metrics};
use crate::error::Result;
use crate::mailboxes::mail_content::message_ids;

const DETAILS_AT_ONCE: usize = 100;
const BYTES_AT_ONCE: u64 = 8 * 1024 * 1024;
const BREAKS_BEFORE_SINGLE_DOWNLOADS: u32 = 3;
const BREAKS_BEFORE_GIVING_UP_A_MESSAGE: u32 = 6;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fate {
    Copy,
    Skip,
    TooLarge,
    Unreadable,
}

struct Decided {
    details: MessageDetails,
    fate: Fate,
}

pub(super) struct Copying<'a> {
    pub(super) imports: &'a Imports,
    pub(super) owner: &'a str,
    pub(super) import: &'a MailImport,
    pub(super) progress: ImportProgress,
}

impl Copying<'_> {
    pub(super) async fn run(&mut self) -> Result<(), Halt> {
        let mailbox = self.imports.destination_of(self.import).await?;
        let account = self.imports.account_of(self.import)?;
        let mut source = self.imports.services.connector.open(&account).await?;
        self.progress.follow(folder_plan::plan(&source.folders().await?));
        self.save().await?;
        let services = &self.imports.services;
        let mut places = Places::of_mailbox(&services.storage.mail, &mailbox, services.clock.now()).await?;
        for position in 0..self.progress.folders.len() {
            if !self.progress.folders[position].is_done {
                self.copy_folder(&mut source, &mailbox, &mut places, position).await?;
            }
        }

        source.sign_out().await;
        Ok(())
    }

    async fn copy_folder(
        &mut self,
        source: &mut ImapSource,
        mailbox: &Mailbox,
        places: &mut Places<'_>,
        position: usize,
    ) -> Result<(), Halt> {
        let folder = &mut self.progress.folders[position];
        let opened = match source.open(&folder.source).await {
            Ok(opened) => opened,
            Err(error @ ImapError::Refused(_)) => {
                folder.is_done = true;
                self.imports.log(LogLevel::Warning, "a folder of a mail account cannot be opened", Some(&error));
                return self.save().await;
            }
            Err(error) => return Err(error.into()),
        };
        if folder.uid_validity != opened.uid_validity {
            folder.start_over(opened.uid_validity);
        }

        let uids = source.uids_after(folder.last_uid).await?;
        folder.count_remaining(uids.len());
        let place = places.of(&folder.target, self.imports.services.clock.now()).await?;
        self.save().await?;
        for chunk in uids.chunks(DETAILS_AT_ONCE) {
            let decided = self.decide(mailbox, source.details(chunk).await?).await?;
            let mut waiting = stretches(&decided, self.bytes_at_once()).into_iter().peekable();
            while let Some(stretch) = waiting.next() {
                self.copy_stretch(source, mailbox, place, position, stretch).await?;
                let last = if waiting.peek().is_none() { chunk.last() } else { None };
                let folder = &mut self.progress.folders[position];
                folder.last_uid = last.copied().unwrap_or(folder.last_uid);
                let last_uid = folder.last_uid;
                folder.count_remaining(uids.len() - uids.partition_point(|uid| *uid <= last_uid));
                self.progress.moves_on();
                self.save().await?;
                self.imports.destination_of(self.import).await?;
            }
        }

        self.progress.folders[position].is_done = true;
        self.save().await
    }

    fn bytes_at_once(&self) -> u64 {
        if self.progress.broken_downloads >= BREAKS_BEFORE_SINGLE_DOWNLOADS { 0 } else { BYTES_AT_ONCE }
    }

    async fn decide(&self, mailbox: &Mailbox, details: Vec<MessageDetails>) -> Result<Vec<Decided>, Halt> {
        let services = &self.imports.services;
        let identified = |details: &MessageDetails| -> Option<(String, i64)> {
            let id = message_ids(&HeaderList::parse(&details.header), HeaderId::MessageId).into_iter().next()?;
            Some((id, i64::try_from(details.size).ok()?))
        };
        let identities: Vec<_> = details.iter().map(identified).collect();
        let asked: Vec<_> = identities.iter().flatten().cloned().collect();
        let known = services.storage.mail.known_messages(mailbox.id, &asked).await?;
        let fate_of = |details: &MessageDetails, identity: Option<(String, i64)>| {
            if details.state.is_deleted || identity.is_some_and(|identity| known.contains(&identity)) {
                Fate::Skip
            } else if details.size > services.max_message_bytes {
                Fate::TooLarge
            } else {
                Fate::Copy
            }
        };
        let mut decided: Vec<_> = details
            .into_iter()
            .zip(identities)
            .map(|(details, identity)| Decided { fate: fate_of(&details, identity), details })
            .collect();
        if self.progress.broken_downloads >= BREAKS_BEFORE_GIVING_UP_A_MESSAGE
            && let Some(first) = decided.iter_mut().find(|decided| decided.fate == Fate::Copy)
        {
            first.fate = Fate::Unreadable;
        }

        Ok(decided)
    }

    async fn copy_stretch(
        &mut self,
        source: &mut ImapSource,
        mailbox: &Mailbox,
        place: Place,
        position: usize,
        stretch: &[Decided],
    ) -> Result<(), Halt> {
        let wanted = stretch.iter().filter(|decided| decided.fate == Fate::Copy);
        let uids: Vec<u32> = wanted.map(|decided| decided.details.uid).collect();
        let mut contents = self.download(source, &uids).await?;
        let max_message_bytes = self.imports.services.max_message_bytes;
        let mut fates = Vec::with_capacity(stretch.len());
        let mut found = Vec::with_capacity(uids.len());
        for Decided { details, fate } in stretch {
            let content = contents.remove(&details.uid).filter(|content| !content.is_empty());
            fates.push(match content {
                Some(raw) if raw.len() as u64 > max_message_bytes => Fate::TooLarge,
                Some(raw) => {
                    found.push(FoundMail { raw, state: details.state, received_at: details.received_at, place });
                    Fate::Copy
                }
                None if *fate == Fate::Copy => Fate::Unreadable,
                None => *fate,
            });
        }

        let mut results = self.imports.store(mailbox, found).await?.into_iter();
        for (Decided { details, .. }, fate) in stretch.iter().zip(fates) {
            let outcome = match fate {
                Fate::Copy => match results.next() {
                    Some(MailStoreResult::Stored(_)) => "copied",
                    Some(MailStoreResult::Duplicate(_)) => "skipped",
                    Some(MailStoreResult::OverQuota) => {
                        self.save().await?;
                        return Err(ImportProblem::MailboxFull.into());
                    }
                    Some(MailStoreResult::FolderNotFound) | None => return Err(ImportProblem::Interrupted.into()),
                },
                Fate::Skip => "skipped",
                Fate::TooLarge => {
                    self.progress.not_copied.too_large += 1;
                    "too_large"
                }
                Fate::Unreadable => {
                    self.progress.not_copied.unreadable += 1;
                    "unreadable"
                }
            };
            metrics::MESSAGES.add_for(&[outcome], 1);
            let folder = &mut self.progress.folders[position];
            let count = if outcome == "copied" { &mut folder.copied } else { &mut folder.skipped };
            *count += 1;
            folder.last_uid = details.uid;
        }

        Ok(())
    }

    async fn download(&mut self, source: &mut ImapSource, uids: &[u32]) -> Result<HashMap<u32, Bytes>, Halt> {
        if uids.is_empty() {
            return Ok(HashMap::new());
        }

        match source.messages(uids).await {
            Ok(messages) => Ok(messages.into_iter().collect()),
            Err(error) => {
                self.progress.broken_downloads += 1;
                Err(error.into())
            }
        }
    }

    async fn save(&mut self) -> Result<(), Halt> {
        let services = &self.imports.services;
        let (record, lease_until) = (self.progress.to_record(), services.clock.now() + LEASE);
        let config = &services.storage.config;
        let is_ours = config.save_mail_import_progress(self.import.id, self.owner, &record, lease_until).await?;
        if is_ours { Ok(()) } else { Err(Halt::TakenAway) }
    }
}

fn stretches(decided: &[Decided], max_bytes: u64) -> Vec<&[Decided]> {
    let mut stretches = Vec::new();
    let (mut start, mut bytes) = (0, 0);
    for (position, Decided { details, fate }) in decided.iter().enumerate() {
        if *fate != Fate::Copy {
            continue;
        }

        if bytes > 0 && bytes + details.size > max_bytes {
            stretches.push(&decided[start..position]);
            (start, bytes) = (position, 0);
        }

        bytes += details.size.max(1);
    }

    stretches.push(&decided[start..]);
    stretches
}
