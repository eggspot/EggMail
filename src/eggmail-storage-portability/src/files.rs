use std::fs;
use std::io::{self, Write as _};
use std::path::{Component, Path, PathBuf};

use crate::error::{PortabilityError, Result};

pub(crate) async fn in_background<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    let finished = tokio::task::spawn_blocking(work).await;
    finished.unwrap_or_else(|error| Err(PortabilityError::failed("A file operation stopped.").caused_by(error)))
}

pub(crate) fn unusable(path: &Path, error: io::Error) -> PortabilityError {
    PortabilityError::failed(format!("'{}' cannot be used: {error}", path.display())).caused_by(error)
}

pub(crate) fn full_path(path: &Path) -> Result<PathBuf> {
    let full = std::path::absolute(path).map_err(|error| unusable(path, error))?;
    Ok(full.components().collect())
}

pub(crate) fn confined(root: &Path, relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    let is_inside = path.components().all(|part| matches!(part, Component::Normal(_)));
    (is_inside && !relative.is_empty()).then(|| root.join(path))
}

pub(crate) fn is_empty_or_missing(directory: &Path) -> Result<bool> {
    match fs::read_dir(directory) {
        Ok(mut entries) => Ok(entries.next().is_none()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Err(error) => Err(unusable(directory, error)),
    }
}

pub(crate) fn files_below(root: &Path, directory: &Path) -> Result<Vec<String>> {
    let entries = match fs::read_dir(directory) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries.map_err(|error| unusable(directory, error))?,
    };
    let mut found = Vec::new();
    for entry in entries {
        let path = entry.map_err(|error| unusable(directory, error))?.path();
        if fs::symlink_metadata(&path).map_err(|error| unusable(&path, error))?.is_dir() {
            found.extend(files_below(root, &path)?);
        } else if let Ok(relative) = path.strip_prefix(root) {
            let parts: Vec<_> = relative.components().map(|part| part.as_os_str().to_string_lossy()).collect();
            found.push(parts.join("/"));
        }
    }

    found.sort();
    Ok(found)
}

pub(crate) fn create(path: &Path, content: &[u8]) -> Result<()> {
    let write = || {
        if let Some(parent) = path.parent() {
            create_private_directory(parent)?;
        }

        fs::File::create_new(path)?.write_all(content)
    };
    write().map_err(|error| unusable(path, error))
}

pub(crate) fn replace(path: &Path, content: &[u8]) -> Result<()> {
    let temporary = path.with_added_extension("tmp");
    let write = || {
        let mut file = fs::File::create(&temporary)?;
        file.write_all(content)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    };
    write().map_err(|error| unusable(path, error))
}

pub(crate) fn create_private_directory(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)
}

pub(crate) fn free_space(path: &Path) -> io::Result<u64> {
    let existing = path.ancestors().find(|ancestor| ancestor.exists()).unwrap_or(path);
    fs4::available_space(existing)
}
