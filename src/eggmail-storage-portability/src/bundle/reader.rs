use std::fs::{self, File};
use std::io::{self, Read as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use aws_lc_rs::digest::{Context, Digest, SHA256, digest};

use super::manifest::{BundleFile, MANIFEST_NAME, Manifest};
use crate::error::{ErrorKind, PortabilityError, Result};
use crate::files::{confined, files_below, full_path, in_background, unusable};

const BUFFER_LENGTH: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct BundleCheck {
    pub problems: Vec<String>,
    pub files: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct BundleReader {
    root: PathBuf,
    manifest: Arc<Manifest>,
}

impl BundleReader {
    pub async fn open(directory: &Path) -> Result<Self> {
        let root = full_path(directory)?;
        in_background(move || {
            let path = root.join(MANIFEST_NAME);
            let json = match fs::read(&path) {
                Err(error) if is_missing(&error) => {
                    return Err(PortabilityError::damaged(format!(
                        "'{}' is not a complete bundle ({MANIFEST_NAME} is missing).",
                        root.display()
                    )));
                }
                json => json.map_err(|error| unusable(&path, error))?,
            };
            let manifest = Manifest::of_json(&json)?;
            if let Some(file) = manifest.files.iter().find(|file| confined(&root, &file.path).is_none()) {
                return Err(escaping(&file.path));
            }

            Ok(Self { root, manifest: Arc::new(manifest) })
        })
        .await
    }

    pub async fn exists_in(directory: &Path) -> Result<bool> {
        let path = full_path(directory)?.join(MANIFEST_NAME);
        in_background(move || path.try_exists().map_err(|error| unusable(&path, error))).await
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    pub fn into_parts(self) -> (PathBuf, Manifest) {
        (self.root, Arc::unwrap_or_clone(self.manifest))
    }

    pub async fn read(&self, file: &BundleFile) -> Result<Vec<u8>> {
        let (bundle, file) = (self.clone(), file.clone());
        in_background(move || {
            let path = bundle.path_of(&file)?;
            check_length(&path, &file)?;
            let content = fs::read(&path).map_err(|error| unusable(&path, error))?;
            check_hash(&file, &digest(&SHA256, &content))?;
            Ok(content)
        })
        .await
    }

    pub async fn check(&self, file: &BundleFile) -> Result<()> {
        let (bundle, file) = (self.clone(), file.clone());
        in_background(move || bundle.check_now(&file)).await
    }

    pub async fn check_all(&self) -> Result<BundleCheck> {
        let bundle = self.clone();
        in_background(move || {
            let mut check = BundleCheck::default();
            for file in &bundle.manifest.files {
                check.files += 1;
                match bundle.check_now(file) {
                    Ok(()) => check.bytes += file.bytes,
                    Err(error) if error.kind() == ErrorKind::DamagedBundle => check.problems.push(error.to_string()),
                    Err(error) => return Err(error),
                }
            }

            let present = files_below(&bundle.root, &bundle.root)?.into_iter();
            let unlisted = present.filter(|path| path != MANIFEST_NAME && bundle.manifest.file(path).is_none());
            check.problems.extend(unlisted.map(|path| format!("{path}: file is not listed in the manifest")));
            Ok(check)
        })
        .await
    }

    fn check_now(&self, file: &BundleFile) -> Result<()> {
        let path = self.path_of(file)?;
        check_length(&path, file)?;
        check_hash(file, &digest_of(&path).map_err(|error| unusable(&path, error))?)
    }

    fn path_of(&self, file: &BundleFile) -> Result<PathBuf> {
        confined(&self.root, &file.path).ok_or_else(|| escaping(&file.path))
    }
}

fn escaping(path: &str) -> PortabilityError {
    PortabilityError::damaged(format!("The path '{path}' in the manifest escapes the bundle directory."))
}

fn is_missing(error: &io::Error) -> bool {
    matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory)
}

fn check_length(path: &Path, file: &BundleFile) -> Result<()> {
    let found = match fs::metadata(path) {
        Err(error) if is_missing(&error) => {
            return Err(PortabilityError::damaged(format!("{}: file is missing from the bundle", file.path)));
        }
        found => found.map_err(|error| unusable(path, error))?.len(),
    };
    if found == file.bytes {
        return Ok(());
    }

    Err(PortabilityError::damaged(format!(
        "{}: size {found} differs from the manifest ({}); the bundle is damaged or was modified",
        file.path, file.bytes
    )))
}

fn check_hash(file: &BundleFile, hash: &Digest) -> Result<()> {
    if file.has_hash(hash.as_ref()) {
        return Ok(());
    }

    Err(PortabilityError::damaged(format!(
        "{}: SHA-256 differs from the manifest; the bundle is damaged or was modified",
        file.path
    )))
}

fn digest_of(path: &Path) -> io::Result<Digest> {
    let mut file = File::open(path)?;
    let mut context = Context::new(&SHA256);
    let mut buffer = vec![0; BUFFER_LENGTH];
    loop {
        let length = file.read(&mut buffer)?;
        if length == 0 {
            return Ok(context.finish());
        }

        context.update(&buffer[..length]);
    }
}
