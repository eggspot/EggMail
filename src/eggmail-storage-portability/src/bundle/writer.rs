use std::path::{Path, PathBuf};
use std::{fs, mem};

use aws_lc_rs::digest::{SHA256, digest};
use eggmail_core::hex;

use super::manifest::{BundleFile, FileKind, MANIFEST_NAME, Manifest};
use super::reader::BundleReader;
use crate::error::{PortabilityError, Result};
use crate::files::{
    confined, create, create_private_directory, files_below, full_path, in_background, is_empty_or_missing, replace,
    unusable,
};

#[derive(Debug, Clone)]
pub struct NewFile {
    pub path: String,
    pub kind: FileKind,
    pub table: String,
    pub day: Option<String>,
    pub rows: u64,
    pub content: Vec<u8>,
}

#[derive(Debug)]
pub struct BundleWriter {
    root: PathBuf,
    pub manifest: Manifest,
}

impl BundleWriter {
    pub async fn create(directory: &Path, manifest: Manifest) -> Result<Self> {
        let root = full_path(directory)?;
        let folder = root.clone();
        in_background(move || {
            if is_empty_or_missing(&folder)? {
                return create_private_directory(&folder).map_err(|error| unusable(&folder, error));
            }

            Err(PortabilityError::refused(format!(
                "The bundle directory '{}' is not empty and holds no complete bundle; use an empty directory.",
                folder.display()
            )))
        })
        .await?;
        Ok(Self { root, manifest })
    }

    pub fn continuing(bundle: BundleReader) -> Self {
        let (root, manifest) = bundle.into_parts();
        Self { root, manifest }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub async fn add(&mut self, file: NewFile) -> Result<()> {
        let NewFile { path, kind, table, day, rows, content } = file;
        let full = confined(&self.root, &path).ok_or_else(|| {
            PortabilityError::failed(format!("The path '{path}' escapes the bundle directory."))
        })?;
        let bytes = content.len() as u64;
        let sha256 = in_background(move || {
            create(&full, &content)?;
            Ok(hex::encode(digest(&SHA256, &content).as_ref()))
        })
        .await?;
        self.manifest.files.push(BundleFile { path, kind, table, day, rows, bytes, sha256 });
        Ok(())
    }

    pub async fn remove_unlisted_below(&self, folder: &str) -> Result<usize> {
        let (root, directory) = (self.root.clone(), self.root.join(folder));
        let manifest = self.manifest.clone();
        in_background(move || {
            let found = files_below(&root, &directory)?;
            let unlisted: Vec<_> = found.iter().filter(|path| manifest.file(path).is_none()).collect();
            for path in &unlisted {
                let path = root.join(path);
                fs::remove_file(&path).map_err(|error| unusable(&path, error))?;
            }

            Ok(unlisted.len())
        })
        .await
    }

    pub async fn save_manifest(&mut self) -> Result<()> {
        let mut files = mem::take(&mut self.manifest.files);
        files.sort_by(|a, b| a.path.cmp(&b.path));
        self.manifest.files = files;
        let (path, json) = (self.root.join(MANIFEST_NAME), self.manifest.to_json()?);
        in_background(move || replace(&path, &json)).await
    }
}
