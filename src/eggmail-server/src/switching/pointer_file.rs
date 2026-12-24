use std::fs::{self, File, OpenOptions};
use std::io::{self, ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use eggmail_core::ids;
use eggmail_storage_portability::{PortabilityError, Result};
use serde_json::{Map, Value};
use uuid::Uuid;

use super::pointer::PointerSetting;
use crate::settings::layers::{BootstrapFile, key_below};

const KEPT: &str = ".pre-";
const WAS_ABSENT: &str = ".none-";
const UNFINISHED: &str = ".tmp";

pub struct PointerFile {
    path: PathBuf,
}

impl PointerFile {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(super) fn write<'s>(
        &self,
        switch_id: Uuid,
        settings: impl IntoIterator<Item = &'s PointerSetting>,
    ) -> Result<()> {
        let current = existing(fs::read(&self.path)).map_err(|error| self.unusable(error))?;
        let mut content = match &current {
            Some(current) => self.parse(current)?,
            None => Map::new(),
        };
        self.keep(switch_id, current.as_deref()).map_err(|error| self.unusable(error))?;
        for setting in settings {
            remove(&mut content, &setting.key);
            insert(&mut content, &setting.key, &setting.value);
        }

        let text = format!("{:#}\n", Value::Object(content));
        replace(&self.path, text.as_bytes()).map_err(|error| self.unusable(error))
    }

    pub fn restore(&self, switch_id: Uuid) -> Result<()> {
        let (kept, was_absent) = self.traces_of(switch_id);
        let restored = existing(fs::rename(&kept, &self.path)).and_then(|restored| {
            if restored.is_none() && was_absent.exists() {
                existing(fs::remove_file(&self.path))?;
            }

            existing(fs::remove_file(&was_absent)).map(drop)
        });
        restored.map_err(|error| self.unusable(error))
    }

    pub fn forget(&self, switch_id: Uuid) -> Result<()> {
        let (kept, was_absent) = self.traces_of(switch_id);
        for trace in [kept, was_absent] {
            existing(fs::remove_file(trace)).map_err(|error| self.unusable(error))?;
        }

        Ok(())
    }

    pub fn before_activation(&self) -> Option<BootstrapFile> {
        let name = self.path.file_name()?.to_str()?;
        let traces = |mark: &str| {
            let start = format!("{name}{mark}");
            let files = fs::read_dir(directory_of(&self.path)).into_iter().flatten().flatten();
            files.map(|file| file.path()).filter(move |path| {
                path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(&start))
            })
        };
        let kept = traces(KEPT).max().map(BootstrapFile::At);
        kept.or_else(|| traces(WAS_ABSENT).next().map(|_| BootstrapFile::Ignored))
    }

    fn keep(&self, switch_id: Uuid, current: Option<&[u8]>) -> io::Result<()> {
        fs::create_dir_all(directory_of(&self.path))?;
        let (kept, was_absent) = self.traces_of(switch_id);
        if kept.exists() || was_absent.exists() {
            return Ok(());
        }

        match current {
            Some(current) => replace(&kept, current),
            None => replace(&was_absent, &[]),
        }
    }

    fn traces_of(&self, switch_id: Uuid) -> (PathBuf, PathBuf) {
        let trace = |mark: &str| with_suffix(&self.path, &format!("{mark}{}", ids::compact(switch_id)));
        (trace(KEPT), trace(WAS_ABSENT))
    }

    fn parse(&self, content: &[u8]) -> Result<Map<String, Value>> {
        let content = content.strip_prefix("\u{feff}".as_bytes()).unwrap_or(content);
        serde_json::from_slice(content).map_err(|error| {
            let problem = format!("The bootstrap file {} does not hold a JSON object.", self.path.display());
            PortabilityError::failed(problem).caused_by(error)
        })
    }

    fn unusable(&self, error: io::Error) -> PortabilityError {
        let problem = format!("The bootstrap file {} cannot be changed: {error}", self.path.display());
        PortabilityError::failed(problem).caused_by(error)
    }
}

fn directory_of(path: &Path) -> &Path {
    path.parent().filter(|directory| !directory.as_os_str().is_empty()).unwrap_or(Path::new("."))
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn existing<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn replace(path: &Path, content: &[u8]) -> io::Result<()> {
    let unfinished = with_suffix(path, UNFINISHED);
    let mut file = create_private(&unfinished)?;
    file.write_all(content)?;
    file.sync_all()?;
    drop(file);
    fs::rename(&unfinished, path)
}

fn create_private(path: &Path) -> io::Result<File> {
    existing(fs::remove_file(path))?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn remove(members: &mut Map<String, Value>, key: &str) {
    members.retain(|name, member| {
        if let (Some(rest), Value::Object(members)) = (key_below(key, name), member) {
            remove(members, rest);
        }

        !name.eq_ignore_ascii_case(key)
    });
}

fn insert(members: &mut Map<String, Value>, key: &str, value: &str) {
    let Some((section, rest)) = key.split_once(':') else {
        members.insert(key.to_owned(), value.into());
        return;
    };
    let known = members.keys().find(|name| name.eq_ignore_ascii_case(section)).cloned();
    let section = members.entry(known.unwrap_or_else(|| section.to_owned())).or_insert(Value::Null);
    if !section.is_object() {
        *section = Value::Object(Map::new());
    }

    if let Value::Object(members) = section {
        insert(members, rest, value);
    }
}
