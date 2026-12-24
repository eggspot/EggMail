use std::sync::{Mutex, PoisonError};

use super::file::SqliteFile;
use super::writer::run_now;
use crate::engine::{Session, Work};
use crate::error::{Result, StorageError};

const IDLE_READERS: usize = 16;

pub(crate) struct Readers {
    file: SqliteFile,
    idle: Mutex<Option<Vec<Session>>>,
}

impl Readers {
    pub(crate) fn new(file: SqliteFile) -> Self {
        Self { file, idle: Mutex::new(Some(Vec::new())) }
    }

    pub(crate) fn run<I: Sync, T: Send>(
        &self,
        input: &I,
        work: impl for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Sync,
    ) -> Result<T> {
        let mut session = self.take()?;
        let result = run_now(work(&mut session, input));
        if result.is_ok() {
            self.give_back(session);
        }

        result
    }

    pub(crate) fn close(&self) {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner).take();
    }

    fn take(&self) -> Result<Session> {
        let idle = match self.idle.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
            Some(idle) => idle.pop(),
            None => return Err(StorageError::unavailable("The readers of the database are closed.")),
        };
        idle.map_or_else(|| self.file.open_for_reading().map(Session::Sqlite), Ok)
    }

    fn give_back(&self, session: Session) {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(idle) = idle.as_mut().filter(|idle| idle.len() < IDLE_READERS) {
            idle.push(session);
        }
    }
}

#[cfg(test)]
mod tests;
