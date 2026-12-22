use std::error::Error;
use std::fmt;

use eggmail_core::secrets::SecretError;
use eggmail_storage::StorageError;

pub type Result<T, E = ServerError> = std::result::Result<T, E>;

#[derive(Debug)]
pub struct ServerError {
    message: String,
    cause: Option<Box<dyn Error + Send + Sync>>,
}

impl ServerError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), cause: None }
    }

    pub fn of(error: impl Error + Send + Sync + 'static) -> Self {
        Self::new(error.to_string()).caused_by(error)
    }

    pub fn caused_by(mut self, cause: impl Into<Box<dyn Error + Send + Sync>>) -> Self {
        self.cause = Some(cause.into());
        self
    }

    pub fn storage_error(&self) -> Option<&StorageError> {
        self.cause.as_deref()?.downcast_ref()
    }

    pub fn is_conflict(&self) -> bool {
        self.storage_error().is_some_and(StorageError::is_conflict)
    }
}

impl fmt::Display for ServerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for ServerError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.cause.as_deref().map(|cause| cause as &(dyn Error + 'static))
    }
}

impl From<StorageError> for ServerError {
    fn from(error: StorageError) -> Self {
        Self::new(error.to_string()).caused_by(error)
    }
}

impl From<SecretError> for ServerError {
    fn from(error: SecretError) -> Self {
        Self::new(error.to_string()).caused_by(error)
    }
}
