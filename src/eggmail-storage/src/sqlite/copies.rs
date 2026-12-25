use std::fs;
use std::path::{Path, PathBuf};

use super::file::SqliteFile;
use crate::engine::values;
use crate::error::{Result, StorageError};

pub(crate) fn copy_files(files: &[SqliteFile], target: &Path) -> Result<()> {
    let mut unfinished = target.as_os_str().to_owned();
    unfinished.push(".partial");
    let unfinished = PathBuf::from(unfinished);
    let copied = copy_into(files, &unfinished, target);
    if copied.is_err() {
        let _ = fs::remove_dir_all(&unfinished);
    }

    copied
}

fn copy_into(files: &[SqliteFile], unfinished: &Path, target: &Path) -> Result<()> {
    let name_failure = |error: std::io::Error| {
        StorageError::unavailable(format!("The backup {} cannot be written: {error}", target.display()))
            .caused_by(error)
    };
    if unfinished.exists() {
        fs::remove_dir_all(unfinished).map_err(name_failure)?;
    }

    fs::create_dir_all(unfinished).map_err(name_failure)?;
    for file in files {
        let copy = unfinished.join(file.name());
        let copy = copy.to_str().ok_or_else(|| StorageError::invalid_input("The backup path is not valid UTF-8."))?;
        let mut session = file.open_for_reading()?;
        session.run_script("PRAGMA query_only=OFF")?;
        session.execute("VACUUM INTO $1", &values![copy])?;
    }

    fs::rename(unfinished, target).map_err(name_failure)
}
