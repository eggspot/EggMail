use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::path::Path;

use eggmail_core::ids;
use eggmail_storage::{StorageBackend, StorageOptions};

use crate::error::{Result, ServerError};

pub const LOCK_FILE_NAME: &str = ".eggmail.lock";

pub struct DataDirectoryLock {
    _file: File,
}

impl DataDirectoryLock {
    pub fn acquire(directory: &Path) -> Result<Self> {
        let path = directory.join(LOCK_FILE_NAME);
        let unusable = |error: io::Error| {
            ServerError::new(format!("The lock file {} cannot be used: {error}", path.display())).caused_by(error)
        };
        std::fs::create_dir_all(directory).map_err(unusable)?;
        let options = OpenOptions::new().read(true).write(true).create(true).truncate(false).clone();
        let file = options.open(&path).map_err(unusable)?;
        match file.try_lock() {
            Ok(()) => Ok(Self { _file: file }),
            Err(TryLockError::WouldBlock) => Err(ServerError::new(format!(
                "Another process is using the data directory '{}' (lock file {}). Stop the EggMail server that owns \
                 it first.",
                directory.display(),
                path.display()
            ))),
            Err(TryLockError::Error(error)) => Err(unusable(error)),
        }
    }

    pub fn for_storage(options: &StorageOptions) -> Result<Option<Self>> {
        match options.backend {
            StorageBackend::Sqlite => Self::acquire(&options.sqlite.data_directory).map(Some),
            StorageBackend::Postgres => Ok(None),
        }
    }
}

pub fn problem_of(directory: &Path) -> Option<String> {
    let probe = directory.join(format!(".eggmail-write-test-{}", ids::compact(ids::new_id())));
    let written = std::fs::create_dir_all(directory)
        .and_then(|()| std::fs::write(&probe, [0]))
        .and_then(|()| std::fs::remove_file(&probe));
    written.err().map(|error| {
        format!(
            "The data directory '{}' cannot be written by this process ({error}). In Docker use a named volume (-v \
             eggmail-data:/data), which is prepared for the container user; for a bind mount make the host directory \
             writable by uid 1654 (chown 1654:1654 <directory>). Elsewhere set Sqlite:DataDirectory to a directory the \
             server may write.",
            directory.display()
        )
    })
}
