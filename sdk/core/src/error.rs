#[derive(Debug, thiserror::Error, uniffi::Error)]
#[uniffi(flat_error)]
pub enum CoreError {
    #[error("the local mail cannot be read or written: {0}")]
    Storage(#[from] rusqlite::Error),
    #[error("the local mail holds something unreadable: {0}")]
    Unreadable(#[from] serde_json::Error),
    #[error("the local mail was made by a newer version of the app")]
    MadeByNewerVersion,
}

pub type Result<T> = std::result::Result<T, CoreError>;
