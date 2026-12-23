#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum FolderUse {
    Inbox,
    Sent,
    Drafts,
    Archive,
    Spam,
    Trash,
    EveryMessage,
    Selection,
}

const ATTRIBUTES: [(&str, FolderUse); 8] = [
    ("\\Sent", FolderUse::Sent),
    ("\\Drafts", FolderUse::Drafts),
    ("\\Archive", FolderUse::Archive),
    ("\\Junk", FolderUse::Spam),
    ("\\Trash", FolderUse::Trash),
    ("\\All", FolderUse::EveryMessage),
    ("\\Flagged", FolderUse::Selection),
    ("\\Important", FolderUse::Selection),
];

const NAMES: [(FolderUse, &[&str]); 6] = [
    (FolderUse::Inbox, &["inbox", "hộp thư đến"]),
    (
        FolderUse::Sent,
        &["sent", "sent items", "sent mail", "sent messages", "sent-mail", "đã gửi", "thư đã gửi", "mục đã gửi"],
    ),
    (FolderUse::Drafts, &["drafts", "draft", "bản nháp", "thư nháp", "nháp"]),
    (FolderUse::Archive, &["archive", "archives", "lưu trữ", "kho lưu trữ"]),
    (
        FolderUse::Spam,
        &["spam", "junk", "junk email", "junk e-mail", "junk mail", "bulk mail", "thư rác", "email rác"],
    ),
    (
        FolderUse::Trash,
        &["trash", "deleted", "deleted items", "deleted messages", "bin", "thùng rác", "mục đã xóa", "mục đã xoá"],
    ),
];

impl FolderUse {
    pub fn of_attributes<S: AsRef<str>>(attributes: &[S]) -> Option<Self> {
        let is_there = |name: &str| attributes.iter().any(|attribute| attribute.as_ref().eq_ignore_ascii_case(name));
        ATTRIBUTES.iter().find(|(name, _)| is_there(name)).map(|(_, folder_use)| *folder_use)
    }

    pub fn of_name(name: &str) -> Option<Self> {
        let name = name.trim().to_lowercase();
        NAMES.iter().find(|(_, names)| names.contains(&name.as_str())).map(|(folder_use, _)| *folder_use)
    }
}
