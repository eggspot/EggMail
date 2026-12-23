use eggmail_core::{ids, timestamps};
use eggmail_storage::records::{MailFolderRole, MailImport, MailImportSource, MailImportState};
use serde::Serialize;
use time::OffsetDateTime;

use crate::api::answers::optional_time;
use crate::imports::folder_plan::Target;
use crate::imports::progress::{FolderProgress, ImportProgress, NotCopied, UploadProgress};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportAnswer {
    id: String,
    source: &'static str,
    name: String,
    state: &'static str,
    problem: Option<String>,
    next_try_at: Option<String>,
    folders: Vec<FolderAnswer>,
    total_messages: Option<i64>,
    copied_messages: i64,
    skipped_messages: i64,
    not_copied: NotCopied,
    created_at: String,
    finished_at: Option<String>,
    upload: Option<UploadAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FolderAnswer {
    name: String,
    role: Option<&'static str>,
    folder: Option<String>,
    total: i64,
    copied: i64,
    skipped: i64,
    is_done: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct UploadAnswer {
    file: String,
    size: u64,
    next_offset: u64,
}

impl FolderAnswer {
    fn of(progress: FolderProgress) -> Self {
        let FolderProgress { name, target, total, copied, skipped, is_done, .. } = progress;
        let (role, folder) = match target {
            Target::Role(role) => (Some(MailFolderRole::name(role)), None),
            Target::Folder(folder) => (None, Some(folder)),
        };
        Self { name, role, folder, total, copied, skipped, is_done }
    }
}

impl From<UploadProgress> for UploadAnswer {
    fn from(upload: UploadProgress) -> Self {
        Self { file: upload.file, size: upload.size, next_offset: upload.next_offset }
    }
}

impl ImportAnswer {
    pub fn of(import: &MailImport) -> Self {
        let progress = ImportProgress::parse(&import.progress_json);
        let is_waiting = import.state == MailImportState::Pending;
        let current = progress.problem.filter(|_| is_waiting || import.state == MailImportState::Paused);
        let next_try_at = progress.try_again_at.filter(|_| is_waiting);
        let next_try_at = next_try_at.and_then(|at| OffsetDateTime::from_unix_timestamp(at).ok());
        let is_counted = import.source != MailImportSource::File && !progress.folders.is_empty();
        Self {
            id: ids::compact(import.id),
            source: import.source.name(),
            name: import.source_name.clone(),
            state: import.state.name(),
            problem: import.last_error.clone().or(current),
            next_try_at: optional_time(next_try_at),
            folders: progress.folders.into_iter().map(FolderAnswer::of).collect(),
            total_messages: is_counted.then_some(import.total_messages),
            copied_messages: import.copied_messages,
            skipped_messages: import.skipped_messages,
            not_copied: progress.not_copied,
            created_at: timestamps::iso_milliseconds(import.created_at),
            finished_at: optional_time(import.finished_at),
            upload: progress.upload.map(UploadAnswer::from),
        }
    }
}
