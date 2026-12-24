#[cfg(test)]
mod tests;

use eggmail_import::{FolderUse, GmailLabels, SourceFolder};
use eggmail_storage::records::MailFolderRole;
use eggmail_storage::stores::mail::normalize_folder_name;
use serde::{Deserialize, Serialize};

use super::progress::FolderProgress;

const SEPARATOR: &str = "/";
const FOLDER_WITHOUT_A_NAME: &str = "Imported";
const WRAPPERS: [&str; 3] = ["inbox", "[gmail]", "[google mail]"];
const OF_ROLE: &str = "role:";
const OF_NAME: &str = "folder:";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Target {
    Role(MailFolderRole),
    Folder(String),
}

impl Target {
    pub fn name(&self) -> &str {
        match self {
            Self::Role(role) => role.name(),
            Self::Folder(name) => name,
        }
    }

    fn of_use(folder_use: FolderUse) -> Option<Self> {
        match folder_use {
            FolderUse::Inbox => Some(Self::Role(MailFolderRole::Inbox)),
            FolderUse::Sent => Some(Self::Role(MailFolderRole::Sent)),
            FolderUse::Drafts => Some(Self::Role(MailFolderRole::Drafts)),
            FolderUse::Archive | FolderUse::EveryMessage => Some(Self::Role(MailFolderRole::Archive)),
            FolderUse::Spam | FolderUse::Trash | FolderUse::Selection => None,
        }
    }

    pub fn of_name(name: &str) -> Option<Self> {
        let name = unwrapped(name);
        match FolderUse::of_name(name) {
            Some(folder_use) => Self::of_use(folder_use),
            None => Some(Self::Folder(usable_name(name))),
        }
    }

    pub fn of_labels(labels: &GmailLabels) -> Option<Self> {
        let is_left_out = labels.is_chat || labels.is_in(FolderUse::Spam) || labels.is_in(FolderUse::Trash);
        if is_left_out {
            return None;
        }

        let uses = [FolderUse::Drafts, FolderUse::Inbox, FolderUse::Sent];
        match (uses.into_iter().find(|folder_use| labels.is_in(*folder_use)), labels.own.first()) {
            (Some(folder_use), _) => Self::of_use(folder_use),
            (None, Some(label)) => Some(Self::Folder(usable_name(label))),
            (None, None) => Some(Self::Role(MailFolderRole::Archive)),
        }
    }
}

impl From<Target> for String {
    fn from(target: Target) -> Self {
        match target {
            Target::Role(role) => format!("{OF_ROLE}{}", role.name()),
            Target::Folder(name) => format!("{OF_NAME}{name}"),
        }
    }
}

impl TryFrom<String> for Target {
    type Error = &'static str;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        let role = text.strip_prefix(OF_ROLE).and_then(MailFolderRole::of_name).map(Self::Role);
        let folder = || text.strip_prefix(OF_NAME).map(|name| Self::Folder(name.to_owned()));
        role.or_else(folder).ok_or("neither the role nor the name of a folder")
    }
}

pub fn plan(folders: &[SourceFolder]) -> Vec<FolderProgress> {
    let used: Vec<_> = folders.iter().map(|folder| (folder, use_of(folder))).collect();
    let left_out: Vec<&str> = used
        .iter()
        .filter(|(_, folder_use)| matches!(folder_use, Some(FolderUse::Spam | FolderUse::Trash)))
        .map(|(folder, _)| folder.name.as_str())
        .collect();
    let is_below_left_out = |folder: &SourceFolder| {
        let below = |parent: &&str| folder.name.strip_prefix(*parent).is_some_and(|rest| rest.starts_with(SEPARATOR));
        left_out.iter().any(below)
    };
    let mut planned: Vec<_> = used
        .into_iter()
        .filter(|(folder, _)| !is_below_left_out(folder))
        .filter_map(|(folder, folder_use)| {
            let target = match folder_use {
                Some(folder_use) => Target::of_use(folder_use)?,
                None => Target::Folder(usable_name(unwrapped(&folder.name))),
            };
            Some((turn_of(folder_use), FolderProgress::new(&folder.id, &folder.name, target)))
        })
        .collect();
    planned.sort_by_cached_key(|(turn, folder)| (*turn, folder.name.to_lowercase()));
    planned.into_iter().map(|(_, folder)| folder).collect()
}

fn use_of(folder: &SourceFolder) -> Option<FolderUse> {
    FolderUse::of_attributes(&folder.attributes).or_else(|| FolderUse::of_name(unwrapped(&folder.name)))
}

fn turn_of(folder_use: Option<FolderUse>) -> u8 {
    match folder_use {
        Some(FolderUse::Inbox) => 0,
        Some(FolderUse::Sent) => 1,
        Some(FolderUse::Drafts) => 2,
        Some(FolderUse::Archive) => 4,
        Some(FolderUse::EveryMessage) => 5,
        _ => 3,
    }
}

fn unwrapped(name: &str) -> &str {
    match name.split_once(SEPARATOR) {
        Some((wrapper, rest)) if WRAPPERS.contains(&wrapper.to_lowercase().as_str()) => rest,
        _ => name,
    }
}

fn usable_name(name: &str) -> String {
    let printable: String = name.chars().filter(|c| !c.is_control()).collect();
    let parts: Vec<&str> = printable.split(SEPARATOR).map(str::trim).filter(|part| !part.is_empty()).collect();
    normalize_folder_name(&parts.join(SEPARATOR)).unwrap_or_else(|| FOLDER_WITHOUT_A_NAME.to_owned())
}
