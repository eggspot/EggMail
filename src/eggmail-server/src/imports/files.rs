#[cfg(test)]
mod tests;

use std::time::Duration;

use bytes::Bytes;
use eggmail_import::{SavedMail, mbox};
use eggmail_mime::{HeaderId, HeaderList};
use eggmail_storage::StorageError;
use eggmail_storage::records::{MailImport, MailStoreResult, Mailbox};

use super::folder_plan::Target;
use super::places::Places;
use super::progress::{ImportProgress, UploadProgress};
use super::storing::FoundMail;
use super::{Imports, metrics};
use crate::error::{Result, ServerError};

pub const PART_KEPT_OPEN: Duration = Duration::from_hours(24);
pub const MORE_THAN_THE_LARGEST_MESSAGE: u64 = 64 * 1024;
const MESSAGES_AT_ONCE: usize = 100;
const DEFAULT_FOLDER: &str = "Imported";
const USUAL_HEADERS: [HeaderId; 5] =
    [HeaderId::From, HeaderId::Date, HeaderId::Subject, HeaderId::MessageId, HeaderId::Received];

pub struct FilePart {
    pub file: String,
    pub folder: Option<String>,
    pub size: u64,
    pub offset: u64,
    pub content: Bytes,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PartRefusal {
    WrongOffset { next_offset: u64 },
    WrongLength { expected: u64 },
    NoMail,
    MailboxFull,
    ChangedMeanwhile,
}

#[derive(Debug)]
pub enum PartError {
    Refused(PartRefusal),
    Failed(ServerError),
}

impl From<PartRefusal> for PartError {
    fn from(refusal: PartRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<ServerError> for PartError {
    fn from(error: ServerError) -> Self {
        Self::Failed(error)
    }
}

impl From<StorageError> for PartError {
    fn from(error: StorageError) -> Self {
        Self::Failed(error.into())
    }
}

enum Saved {
    Mail { mail: SavedMail, target: Target },
    LeftOut,
    TooLarge,
    Unreadable,
}

impl Imports {
    pub fn part_bytes(&self) -> u64 {
        self.services.max_message_bytes + MORE_THAN_THE_LARGEST_MESSAGE
    }

    pub async fn add_part(
        &self,
        mailbox: &Mailbox,
        import: &MailImport,
        part: FilePart,
    ) -> Result<ImportProgress, PartError> {
        let mut progress = ImportProgress::parse(&import.progress_json);
        let expected = self.part_bytes().min(part.size.saturating_sub(part.offset));
        if part.content.len() as u64 != expected || expected == 0 {
            return Err(PartRefusal::WrongLength { expected }.into());
        }

        let upload = upload_of(&progress, &part)?;
        let is_last = part.offset + expected == part.size;
        let mut next = upload.clone();
        let messages: Vec<Bytes> = if upload.is_mbox {
            let split = mbox::split(&part.content, is_last, upload.is_inside_large_message);
            next.next_offset = part.offset + split.read as u64;
            next.is_inside_large_message = split.is_inside_large_message;
            split.messages.into_iter().map(|message| part.content.slice_ref(message)).collect()
        } else {
            next.next_offset = part.size;
            if is_last { vec![part.content.clone()] } else { Vec::new() }
        };
        let is_too_large = if upload.is_mbox {
            next.is_inside_large_message && !upload.is_inside_large_message
        } else {
            !is_last
        };
        if is_too_large {
            count(&mut progress, &Saved::TooLarge);
        }

        let mut places =
            Places::of_mailbox(&self.services.storage.mail, mailbox, self.services.clock.now()).await?;
        for batch in messages.chunks(MESSAGES_AT_ONCE) {
            let saved = self.read_saved(batch.to_vec(), &upload).await?;
            self.store_saved(mailbox, &mut places, &mut progress, saved).await?;
        }

        progress.upload = Some(next);
        let close_after = self.services.clock.now() + PART_KEPT_OPEN;
        let config = &self.services.storage.config;
        let (previous, record) = (import.progress_json.as_str(), progress.to_record());
        if config.save_mail_import_upload(import.id, previous, &record, close_after).await? {
            Ok(progress)
        } else {
            Err(PartRefusal::ChangedMeanwhile.into())
        }
    }

    async fn read_saved(&self, messages: Vec<Bytes>, upload: &UploadProgress) -> Result<Vec<Saved>> {
        let (upload, max_message_bytes) = (upload.clone(), self.services.max_message_bytes);
        let read = move || messages.iter().map(|message| saved_in(message, &upload, max_message_bytes)).collect::<Vec<_>>();
        let saved = tokio::task::spawn_blocking(read).await;
        saved.map_err(|error| ServerError::new("reading a file of mail stopped").caused_by(error))
    }

    async fn store_saved(
        &self,
        mailbox: &Mailbox,
        places: &mut Places<'_>,
        progress: &mut ImportProgress,
        saved: Vec<Saved>,
    ) -> Result<(), PartError> {
        let (mut found, mut targets) = (Vec::new(), Vec::new());
        for saved in saved {
            let Saved::Mail { mail, target } = saved else {
                count(progress, &saved);
                continue;
            };
            let place = places.of(&target, self.services.clock.now()).await?;
            let SavedMail { raw, state, received_at, .. } = mail;
            found.push(FoundMail { raw: raw.into(), state, received_at, place });
            targets.push(target);
        }

        let results = self.store(mailbox, found).await?;
        for (target, result) in targets.iter().zip(results) {
            let is_copied = match result {
                MailStoreResult::Stored(_) => true,
                MailStoreResult::Duplicate(_) => false,
                MailStoreResult::OverQuota => return Err(PartRefusal::MailboxFull.into()),
                MailStoreResult::FolderNotFound => return Err(PartRefusal::ChangedMeanwhile.into()),
            };
            let folder = progress.folder_of(target);
            *(if is_copied { &mut folder.copied } else { &mut folder.skipped }) += 1;
            folder.count_remaining(0);
            metrics::MESSAGES.add_for(&[if is_copied { "copied" } else { "skipped" }], 1);
        }

        Ok(())
    }
}

fn upload_of(progress: &ImportProgress, part: &FilePart) -> Result<UploadProgress, PartRefusal> {
    if part.offset == 0 {
        let is_mbox = mbox::is_mbox(&part.content);
        if !is_mbox && !is_mail(&part.content) {
            return Err(PartRefusal::NoMail);
        }

        return Ok(UploadProgress {
            file: part.file.clone(),
            folder: part.folder.clone(),
            size: part.size,
            next_offset: 0,
            is_mbox,
            is_inside_large_message: false,
        });
    }

    let open = progress.upload.as_ref().filter(|upload| upload.file == part.file && upload.size == part.size);
    let next_offset = open.map_or(0, |upload| upload.next_offset);
    match open {
        Some(upload) if next_offset == part.offset => Ok(upload.clone()),
        _ => Err(PartRefusal::WrongOffset { next_offset }),
    }
}

fn is_mail(content: &[u8]) -> bool {
    let headers = HeaderList::parse(content);
    USUAL_HEADERS.into_iter().any(|header| headers.first_value(header).is_some())
}

fn saved_in(message: &Bytes, upload: &UploadProgress, max_message_bytes: u64) -> Saved {
    let mail = if upload.is_mbox { SavedMail::read(&mbox::unquoted(message)) } else { SavedMail::read(message) };
    if mail.raw.len() as u64 > max_message_bytes {
        return Saved::TooLarge;
    }

    if !is_mail(&mail.raw) {
        return Saved::Unreadable;
    }

    let target = match (&mail.labels, &upload.folder) {
        (Some(labels), _) => Target::of_labels(labels),
        (None, Some(folder)) => Target::of_name(folder),
        (None, None) if upload.is_mbox => Target::of_name(name_without_ending(&upload.file)),
        (None, None) => Some(Target::Folder(DEFAULT_FOLDER.to_owned())),
    };
    match target {
        Some(target) if !mail.state.is_deleted => Saved::Mail { mail, target },
        _ => Saved::LeftOut,
    }
}

fn name_without_ending(file: &str) -> &str {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    name.rsplit_once('.').map_or(name, |(name, _)| name)
}

fn count(progress: &mut ImportProgress, saved: &Saved) {
    let outcome = match saved {
        Saved::TooLarge => {
            progress.not_copied.too_large += 1;
            "too_large"
        }
        Saved::Unreadable => {
            progress.not_copied.unreadable += 1;
            "unreadable"
        }
        Saved::LeftOut => {
            progress.not_copied.left_out += 1;
            "left_out"
        }
        Saved::Mail { .. } => return,
    };
    metrics::MESSAGES.add_for(&[outcome], 1);
}
