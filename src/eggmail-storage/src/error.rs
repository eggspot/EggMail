use std::error::Error;
use std::fmt;
use std::sync::Arc;

pub type Result<T, E = StorageError> = std::result::Result<T, E>;

type Source = Arc<dyn Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConflictReason {
    WebhookEndpointMissing,
    WebhookEndpointInUse,
    AddressTaken,
}

impl ConflictReason {
    pub fn name(self) -> &'static str {
        match self {
            Self::WebhookEndpointMissing => "webhook_endpoint_missing",
            Self::WebhookEndpointInUse => "webhook_endpoint_in_use",
            Self::AddressTaken => "address_taken",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StorageErrorKind {
    Conflict(Option<ConflictReason>),
    InvalidInput,
    Fenced,
    Unavailable,
    Full,
    QueryTimeout,
    Retryable,
    MissingPartition,
    Damaged,
    Failed,
}

#[derive(Debug, Clone)]
pub struct StorageError {
    kind: StorageErrorKind,
    message: String,
    source: Option<Source>,
}

impl StorageError {
    pub fn new(kind: StorageErrorKind, message: impl Into<String>) -> Self {
        Self { kind, message: message.into(), source: None }
    }

    pub fn caused_by(mut self, source: impl Error + Send + Sync + 'static) -> Self {
        self.source = Some(Arc::new(source));
        self
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StorageErrorKind::Conflict(None), message)
    }

    pub fn conflict_because(reason: ConflictReason, message: impl Into<String>) -> Self {
        Self::new(StorageErrorKind::Conflict(Some(reason)), message)
    }

    pub fn invalid_input(message: impl Into<String>) -> Self {
        Self::new(StorageErrorKind::InvalidInput, message)
    }

    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::new(StorageErrorKind::Unavailable, message)
    }

    pub fn damaged(message: impl Into<String>) -> Self {
        Self::new(StorageErrorKind::Damaged, message)
    }

    pub fn failed(message: impl Into<String>) -> Self {
        Self::new(StorageErrorKind::Failed, message)
    }

    pub fn kind(&self) -> StorageErrorKind {
        self.kind
    }

    pub fn conflict_reason(&self) -> Option<ConflictReason> {
        match self.kind {
            StorageErrorKind::Conflict(reason) => reason,
            _ => None,
        }
    }

    pub fn is_conflict(&self) -> bool {
        matches!(self.kind, StorageErrorKind::Conflict(_))
    }

    pub fn is_unavailable(&self) -> bool {
        matches!(self.kind, StorageErrorKind::Unavailable | StorageErrorKind::Full)
    }
}

impl fmt::Display for StorageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for StorageError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.source.as_deref().map(|source| source as &(dyn Error + 'static))
    }
}
