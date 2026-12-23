use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::SystemTime;

use aws_lc_rs::digest::{SHA256, digest};
use bytes::Bytes;
use eggmail_core::{hex, ids};

const UNFINISHED: &str = "partial";
const LARGEST_SHARE: u64 = 8;

struct CachedFile {
    size: u64,
    last_use: u64,
}

#[derive(Default)]
struct Index {
    files: HashMap<String, CachedFile>,
    by_last_use: BTreeMap<u64, String>,
    size: u64,
    uses: u64,
}

impl Index {
    fn note_use(&mut self, name: &str) -> bool {
        let Some(file) = self.files.get_mut(name) else {
            return false;
        };
        self.uses += 1;
        self.by_last_use.remove(&file.last_use);
        file.last_use = self.uses;
        self.by_last_use.insert(self.uses, name.to_owned());
        true
    }

    fn add(&mut self, name: String, size: u64) {
        self.remove(&name);
        self.uses += 1;
        self.by_last_use.insert(self.uses, name.clone());
        self.files.insert(name, CachedFile { size, last_use: self.uses });
        self.size += size;
    }

    fn remove(&mut self, name: &str) {
        if let Some(file) = self.files.remove(name) {
            self.by_last_use.remove(&file.last_use);
            self.size -= file.size;
        }
    }

    fn remove_until(&mut self, max_bytes: u64) -> Vec<String> {
        let mut removed = Vec::new();
        while self.size > max_bytes {
            let Some((_, oldest)) = self.by_last_use.pop_first() else {
                break;
            };
            if let Some(file) = self.files.remove(&oldest) {
                self.size -= file.size;
            }

            removed.push(oldest);
        }

        removed
    }
}

struct Files {
    directory: PathBuf,
    max_bytes: u64,
    index: Mutex<Index>,
}

#[derive(Clone)]
pub struct ObjectCache {
    files: Arc<Files>,
}

impl ObjectCache {
    pub fn open(directory: PathBuf, max_bytes: u64) -> io::Result<Self> {
        fs::create_dir_all(&directory)?;
        let mut found = Vec::new();
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let metadata = entry.metadata()?;
            let path = entry.path();
            if !metadata.is_file() {
                continue;
            }

            if path.extension().is_some_and(|extension| extension == UNFINISHED) {
                fs::remove_file(path)?;
            } else if let Some(name) = entry.file_name().to_str().filter(|name| is_name_of_an_object(name)) {
                let written_at = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                found.push((written_at, name.to_owned(), metadata.len()));
            }
        }

        found.sort_unstable();
        let mut index = Index::default();
        for (_, name, size) in found {
            index.add(name, size);
        }

        let files = Files { directory, max_bytes, index: Mutex::new(index) };
        files.make_room();
        Ok(Self { files: Arc::new(files) })
    }

    pub fn size(&self) -> u64 {
        self.files.index().size
    }

    pub async fn get(&self, object_key: &str) -> Option<Bytes> {
        let name = name_of(object_key);
        self.on_disk(move |files| files.read(&name)).await.flatten()
    }

    pub async fn put(&self, object_key: &str, content: Bytes) {
        let name = name_of(object_key);
        self.on_disk(move |files| files.write(name, &content)).await;
    }

    pub async fn remove(&self, object_key: &str) {
        let name = name_of(object_key);
        self.on_disk(move |files| files.forget(&name)).await;
    }

    async fn on_disk<T: Send + 'static>(&self, work: impl FnOnce(&Files) -> T + Send + 'static) -> Option<T> {
        let files = Arc::clone(&self.files);
        tokio::task::spawn_blocking(move || work(&files)).await.ok()
    }
}

impl Files {
    fn read(&self, name: &str) -> Option<Bytes> {
        if !self.index().note_use(name) {
            return None;
        }

        let content = fs::read(self.directory.join(name)).ok();
        if content.is_none() {
            self.forget(name);
        }

        content.map(Bytes::from)
    }

    fn write(&self, name: String, content: &[u8]) {
        let size = content.len() as u64;
        if size > self.max_bytes / LARGEST_SHARE {
            return;
        }

        let unfinished = self.directory.join(format!("{}.{UNFINISHED}", ids::compact(ids::new_id())));
        let finished = self.directory.join(&name);
        let written = fs::write(&unfinished, content).and_then(|()| fs::rename(&unfinished, finished));
        if written.is_err() {
            let _ = fs::remove_file(&unfinished);
            return;
        }

        self.index().add(name, size);
        self.make_room();
    }

    fn forget(&self, name: &str) {
        self.index().remove(name);
        delete(&self.directory, name);
    }

    fn make_room(&self) {
        let removed = self.index().remove_until(self.max_bytes);
        for name in removed {
            delete(&self.directory, &name);
        }
    }

    fn index(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn delete(directory: &Path, name: &str) {
    let _ = fs::remove_file(directory.join(name));
}

fn name_of(object_key: &str) -> String {
    hex::encode(digest(&SHA256, object_key.as_bytes()).as_ref())
}

fn is_name_of_an_object(name: &str) -> bool {
    name.len() == 64 && name.bytes().all(|byte| byte.is_ascii_hexdigit())
}
