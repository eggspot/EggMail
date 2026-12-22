use std::error::Error;
use std::fmt;
use std::time::Duration;

use eggmail_core::secrets::SecretError;
use eggmail_storage::StorageError;
use instant_acme::Problem;

use crate::error::ServerError;

const SERVER_ERROR: u16 = 500;
const ACCOUNT_UNKNOWN: &str = "accountDoesNotExist";
const TEMPORARY_PROBLEMS: [&str; 3] = ["serverInternal", "badNonce", "rateLimited"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcmeErrorKind {
    Lasting,
    Temporary,
    AccountUnknown,
    ListenerUnavailable,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AcmeError {
    pub kind: AcmeErrorKind,
    pub message: String,
    pub retry_after: Option<Duration>,
}

impl AcmeError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { kind: AcmeErrorKind::Lasting, message: message.into(), retry_after: None }
    }

    pub fn temporary(message: impl Into<String>) -> Self {
        Self { kind: AcmeErrorKind::Temporary, ..Self::new(message) }
    }

    pub fn listener_unavailable(message: impl Into<String>) -> Self {
        Self { kind: AcmeErrorKind::ListenerUnavailable, ..Self::new(message) }
    }

    pub fn is_temporary(&self) -> bool {
        self.kind == AcmeErrorKind::Temporary
    }

    pub(super) fn after(self, retry_after: Option<Duration>) -> Self {
        Self { retry_after, ..self }
    }

    pub(super) fn of_problem(problem: &Problem) -> Self {
        let kind = match name_of(problem) {
            Some(ACCOUNT_UNKNOWN) => AcmeErrorKind::AccountUnknown,
            Some(name) if TEMPORARY_PROBLEMS.contains(&name) => AcmeErrorKind::Temporary,
            _ if problem.status.is_some_and(|status| status >= SERVER_ERROR) => AcmeErrorKind::Temporary,
            _ => AcmeErrorKind::Lasting,
        };
        Self { kind, ..Self::new(format!("ACME server error: {}", description_of(problem))) }
    }
}

pub(super) fn name_of(problem: &Problem) -> Option<&str> {
    let name = problem.r#type.as_deref()?;
    Some(name.rsplit_once(':').map_or(name, |(_, last)| last)).filter(|name| !name.is_empty())
}

pub(super) fn description_of(problem: &Problem) -> String {
    let detail = problem.detail.as_deref().unwrap_or("the CA gave no reason");
    let causes: String = problem.subproblems.iter().map(|cause| format!("; {cause}")).collect();
    match name_of(problem) {
        Some(name) => format!("{detail}{causes} ({name})"),
        None => format!("{detail}{causes}"),
    }
}

impl fmt::Display for AcmeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for AcmeError {}

impl From<ServerError> for AcmeError {
    fn from(error: ServerError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<StorageError> for AcmeError {
    fn from(error: StorageError) -> Self {
        Self::new(error.to_string())
    }
}

impl From<SecretError> for AcmeError {
    fn from(error: SecretError) -> Self {
        Self::new(error.to_string())
    }
}
