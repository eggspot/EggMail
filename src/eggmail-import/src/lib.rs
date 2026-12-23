pub mod folder_use;
pub mod gmail_labels;
mod imap_connection;
mod imap_response;
pub mod imap_source;
pub mod mbox;
pub mod saved_mail;

pub use folder_use::FolderUse;
pub use gmail_labels::GmailLabels;
pub use imap_source::{
    Credentials, ImapError, ImapSecurity, ImapServer, ImapSource, ImapSourceOptions, MessageDetails, OpenFolder,
    SourceFolder,
};
pub use saved_mail::{MailState, SavedMail};
