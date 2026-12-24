use std::error::Error;
use std::fmt;

use eggmail_storage::StorageError;

use crate::requests::PreflightReport;

pub type Result<T, E = PortabilityError> = std::result::Result<T, E>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Refused,
    DamagedBundle,
    Cancelled,
    Failed,
}

#[derive(Debug)]
pub struct PortabilityError {
    kind: ErrorKind,
    message: String,
    preflight: Option<Box<PreflightReport>>,
    cause: Option<Box<dyn Error + Send + Sync>>,
}

impl PortabilityError {
    fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), preflight: None, cause: None }
    }

    pub fn refused(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Refused, message)
    }

    pub fn damaged(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::DamagedBundle, message)
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Failed, message)
    }

    pub(crate) fn cancelled() -> Self {
        Self::new(ErrorKind::Cancelled, "The switch was cancelled.")
    }

    pub(crate) fn failed_preflight(report: PreflightReport) -> Self {
        let problems: Vec<&str> = report.errors().map(|check| check.message.as_str()).collect();
        let message = format!("Preflight failed: {}", problems.join(" "));
        Self { preflight: Some(Box::new(report)), ..Self::refused(message) }
    }

    pub fn caused_by(mut self, cause: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        self.cause = Some(cause.into());
        self
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    pub fn preflight(&self) -> Option<&PreflightReport> {
        self.preflight.as_deref()
    }
}

impl fmt::Display for PortabilityError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for PortabilityError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|cause| cause as &(dyn Error + 'static))
    }
}

impl From<StorageError> for PortabilityError {
    fn from(error: StorageError) -> Self {
        Self::failed(error.to_string()).caused_by(error)
    }
}
