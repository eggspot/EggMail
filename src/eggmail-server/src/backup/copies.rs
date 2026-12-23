use std::cmp::Reverse;
use std::path::{Path, PathBuf};
use std::time::Duration;

use time::format_description::BorrowedFormatItem;
use time::macros::format_description;
use time::{OffsetDateTime, PrimitiveDateTime};

const PREFIX: &str = "eggmail-backup-";
const UNFINISHED_SUFFIX: &str = ".partial";
const STAMP: &[BorrowedFormatItem<'static>] =
    format_description!("[year][month][day]T[hour][minute][second][subsecond digits:3]Z");
const CLOCK_TOLERANCE: Duration = Duration::from_mins(5);

pub(crate) struct BackupCopy {
    pub path: PathBuf,
    pub made_at: OffsetDateTime,
}

pub(crate) struct FoundCopies {
    pub newest_first: Vec<BackupCopy>,
    pub dated_in_the_future: Vec<PathBuf>,
}

pub(crate) struct BackupFolder(PathBuf);

impl BackupFolder {
    pub(crate) fn new(directory: PathBuf) -> Self {
        Self(directory)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }

    pub(crate) fn copies(&self, now: OffsetDateTime) -> FoundCopies {
        let copies = self.directories().filter_map(|(path, name)| Some(BackupCopy { made_at: made_at(&name)?, path }));
        let (mut newest_first, future): (Vec<_>, Vec<_>) =
            copies.partition(|copy| copy.made_at <= now + CLOCK_TOLERANCE);
        newest_first.sort_by_key(|copy| Reverse(copy.made_at));
        FoundCopies { newest_first, dated_in_the_future: future.into_iter().map(|copy| copy.path).collect() }
    }

    pub(crate) fn interrupted(&self) -> Vec<PathBuf> {
        let is_unfinished = |name: &str| name.strip_suffix(UNFINISHED_SUFFIX).and_then(made_at).is_some();
        self.directories().filter(|(_, name)| is_unfinished(name)).map(|(path, _)| path).collect()
    }

    fn directories(&self) -> impl Iterator<Item = (PathBuf, String)> {
        let entries = std::fs::read_dir(&self.0).into_iter().flatten().flatten();
        entries
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
            .filter_map(|entry| Some((entry.path(), entry.file_name().into_string().ok()?)))
    }
}

fn made_at(name: &str) -> Option<OffsetDateTime> {
    let stamp = name.strip_prefix(PREFIX)?;
    let at = PrimitiveDateTime::parse(stamp, STAMP).ok()?.assume_utc();
    at.format(STAMP).is_ok_and(|written| written == stamp).then_some(at)
}
