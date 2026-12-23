use std::error::Error;
use std::fmt;

use eggmail_import::ImapError;
use eggmail_storage::StorageError;

use crate::error::ServerError;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportProblem {
    AddressRefused,
    Unreachable,
    NotSecure,
    SignInRefused,
    Interrupted,
    ServerProblem,
    MailboxFull,
    MailboxClosed,
    NotContinued,
}

impl ImportProblem {
    pub const ALL: [Self; 9] = [
        Self::AddressRefused,
        Self::Unreachable,
        Self::NotSecure,
        Self::SignInRefused,
        Self::Interrupted,
        Self::ServerProblem,
        Self::MailboxFull,
        Self::MailboxClosed,
        Self::NotContinued,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::AddressRefused => "address_refused",
            Self::Unreachable => "unreachable",
            Self::NotSecure => "not_secure",
            Self::SignInRefused => "sign_in_refused",
            Self::Interrupted => "interrupted",
            Self::ServerProblem => "server_problem",
            Self::MailboxFull => "mailbox_full",
            Self::MailboxClosed => "mailbox_closed",
            Self::NotContinued => "not_continued",
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::AddressRefused => "Mail cannot be copied from this server name or port.",
            Self::Unreachable => "The mail server does not answer. Check its name and port.",
            Self::NotSecure => "The mail server offers no encryption that can be trusted.",
            Self::SignInRefused => "The mail server refused the user name or the password.",
            Self::Interrupted => "The mail server broke off the conversation.",
            Self::ServerProblem => "This server could not save the mail.",
            Self::MailboxFull => "The mailbox is full.",
            Self::MailboxClosed => "The mailbox is closed, or the person may no longer change it.",
            Self::NotContinued => "Nobody continued the import in time.",
        }
    }

    pub fn may_pass(self) -> bool {
        matches!(self, Self::Unreachable | Self::NotSecure | Self::Interrupted | Self::ServerProblem)
    }

    pub fn of(error: &ImapError) -> Self {
        match error {
            ImapError::Unreachable(_) => Self::Unreachable,
            ImapError::NotSecure(_) | ImapError::NoEncryptionOffered => Self::NotSecure,
            ImapError::SignInRefused(_) => Self::SignInRefused,
            ImapError::Refused(_)
            | ImapError::Unexpected(_)
            | ImapError::Disconnected(_)
            | ImapError::TimedOut => Self::Interrupted,
        }
    }
}

#[derive(Debug)]
pub enum Halt {
    Problem { problem: ImportProblem, cause: Option<Box<dyn Error + Send + Sync>> },
    TakenAway,
    ServerNotReady,
}

impl Halt {
    pub fn cause(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Problem { cause: Some(cause), .. } => Some(&**cause),
            _ => None,
        }
    }
}

impl fmt::Display for Halt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Problem { problem, .. } => problem.name(),
            Self::TakenAway => "taken away",
            Self::ServerNotReady => "not ready",
        })
    }
}

impl From<ImportProblem> for Halt {
    fn from(problem: ImportProblem) -> Self {
        Self::Problem { problem, cause: None }
    }
}

impl From<ImapError> for Halt {
    fn from(error: ImapError) -> Self {
        Self::Problem { problem: ImportProblem::of(&error), cause: Some(Box::new(error)) }
    }
}

impl From<ServerError> for Halt {
    fn from(error: ServerError) -> Self {
        Self::Problem { problem: ImportProblem::ServerProblem, cause: Some(Box::new(error)) }
    }
}

impl From<StorageError> for Halt {
    fn from(error: StorageError) -> Self {
        ServerError::from(error).into()
    }
}
