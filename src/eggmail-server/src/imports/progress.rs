#[cfg(test)]
mod tests;

use eggmail_storage::records::MailImportProgress;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use super::folder_plan::Target;
use super::problem::ImportProblem;

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ImportProgress {
    pub server: Option<ServerAddress>,
    pub folders: Vec<FolderProgress>,
    pub not_copied: NotCopied,
    pub upload: Option<UploadProgress>,
    pub problem: Option<String>,
    pub try_again_at: Option<i64>,
    pub failures: u32,
    pub broken_downloads: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerAddress {
    pub host: String,
    pub port: u16,
    pub starts_unencrypted: bool,
    pub user_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderProgress {
    pub source: String,
    pub name: String,
    pub target: Target,
    pub uid_validity: u32,
    pub last_uid: u32,
    pub total: i64,
    pub copied: i64,
    pub skipped: i64,
    pub is_done: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotCopied {
    pub left_out: i64,
    pub too_large: i64,
    pub unreadable: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UploadProgress {
    pub file: String,
    pub folder: Option<String>,
    pub size: u64,
    pub next_offset: u64,
    pub is_mbox: bool,
    pub is_inside_large_message: bool,
}

impl UploadProgress {
    pub fn is_complete(&self) -> bool {
        self.next_offset >= self.size
    }
}

impl FolderProgress {
    pub fn new(source: &str, name: &str, target: Target) -> Self {
        Self {
            source: source.to_owned(),
            name: name.to_owned(),
            target,
            uid_validity: 0,
            last_uid: 0,
            total: 0,
            copied: 0,
            skipped: 0,
            is_done: false,
        }
    }

    pub fn start_over(&mut self, uid_validity: u32) {
        *self = Self { uid_validity, ..Self::new(&self.source, &self.name, self.target.clone()) };
    }

    pub fn count_remaining(&mut self, remaining: usize) {
        self.total = self.copied + self.skipped + remaining as i64;
    }
}

impl ImportProgress {
    pub fn parse(json: &str) -> Self {
        serde_json::from_str(json).unwrap_or_default()
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string(self).expect("the progress holds only text, numbers and flags")
    }

    pub fn to_record(&self) -> MailImportProgress {
        let sum = |count: fn(&FolderProgress) -> i64| self.folders.iter().map(count).sum();
        MailImportProgress {
            progress_json: self.to_json(),
            total_messages: sum(|folder| folder.total),
            copied_messages: sum(|folder| folder.copied),
            skipped_messages: sum(|folder| folder.skipped),
        }
    }

    pub fn follow(&mut self, planned: Vec<FolderProgress>) {
        let known = std::mem::take(&mut self.folders);
        let continued = |new: FolderProgress| match known.iter().find(|folder| folder.source == new.source) {
            Some(folder) => FolderProgress { name: new.name, target: new.target, ..folder.clone() },
            None => new,
        };
        self.folders = planned.into_iter().map(continued).collect();
    }

    pub fn folder_of(&mut self, target: &Target) -> &mut FolderProgress {
        let position = self.folders.iter().position(|folder| folder.target == *target);
        let position = position.unwrap_or_else(|| {
            self.folders.push(FolderProgress::new("", target.name(), target.clone()));
            self.folders.len() - 1
        });
        &mut self.folders[position]
    }

    pub fn moves_on(&mut self) {
        (self.problem, self.try_again_at, self.failures, self.broken_downloads) = (None, None, 0, 0);
    }

    pub fn starts_again(&mut self) {
        self.moves_on();
        self.not_copied = NotCopied::default();
        for folder in &mut self.folders {
            folder.is_done = false;
        }
    }

    pub fn fails_with(&mut self, problem: ImportProblem, try_again_at: Option<OffsetDateTime>) {
        self.problem = Some(problem.name().to_owned());
        self.try_again_at = try_again_at.map(OffsetDateTime::unix_timestamp);
        self.failures += 1;
    }
}
