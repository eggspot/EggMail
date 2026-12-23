#[cfg(test)]
mod tests;

use crate::folder_use::FolderUse;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GmailLabels {
    pub is_unread: bool,
    pub is_starred: bool,
    pub is_chat: bool,
    pub uses: Vec<FolderUse>,
    pub own: Vec<String>,
}

enum Meaning {
    Unread,
    Starred,
    Chat,
    Nothing,
    Use(FolderUse),
}

const UNREAD: &[&str] = &["unread", "chưa đọc", "thư chưa đọc"];
const STARRED: &[&str] = &["starred", "có gắn dấu sao", "đã gắn dấu sao", "gắn dấu sao"];
const CHAT: &[&str] = &["chat", "chats", "trò chuyện"];
const NOTHING: &[&str] = &["opened", "important", "archived", "đã mở", "quan trọng", "đã lưu trữ"];
const CATEGORIES: [&str; 2] = ["category ", "danh mục "];

impl GmailLabels {
    pub fn parse(value: &str) -> Self {
        let mut labels = Self::default();
        for label in split(value) {
            match meaning_of(&label) {
                Some(Meaning::Unread) => labels.is_unread = true,
                Some(Meaning::Starred) => labels.is_starred = true,
                Some(Meaning::Chat) => labels.is_chat = true,
                Some(Meaning::Use(folder_use)) => labels.uses.push(folder_use),
                Some(Meaning::Nothing) => {}
                None => labels.own.push(label),
            }
        }

        labels
    }

    pub fn is_in(&self, folder_use: FolderUse) -> bool {
        self.uses.contains(&folder_use)
    }
}

fn meaning_of(label: &str) -> Option<Meaning> {
    let name = label.to_lowercase();
    let is_one_of = |names: &[&str]| names.contains(&name.as_str());
    if is_one_of(UNREAD) {
        Some(Meaning::Unread)
    } else if is_one_of(STARRED) {
        Some(Meaning::Starred)
    } else if is_one_of(CHAT) {
        Some(Meaning::Chat)
    } else if is_one_of(NOTHING) || CATEGORIES.iter().any(|start| name.starts_with(start)) {
        Some(Meaning::Nothing)
    } else {
        FolderUse::of_name(&name).filter(|folder_use| *folder_use != FolderUse::Archive).map(Meaning::Use)
    }
}

fn split(value: &str) -> Vec<String> {
    let mut labels = vec![String::new()];
    let mut is_quoted = false;
    for c in value.chars() {
        match c {
            '"' => is_quoted = !is_quoted,
            ',' if !is_quoted => labels.push(String::new()),
            _ => labels.last_mut().expect("there is always a label being read").push(c),
        }
    }

    labels.into_iter().map(|label| label.trim().to_owned()).filter(|label| !label.is_empty()).collect()
}
