use std::sync::{Mutex, PoisonError};

use super::file::SqliteFile;
use super::writer::run_now;
use crate::engine::{Session, Work};
use crate::error::Result;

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
        in_snapshot: bool,
    ) -> Result<T> {
        let mut session = self.take()?;
        let result = if in_snapshot {
            run_in_snapshot(&mut session, input, work)
        } else {
            run_now(work(&mut session, input))
        };
        if result.is_ok() {
            self.give_back(session);
        }

        result
    }

    pub(crate) fn close(&self) {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner).take();
    }

    fn take(&self) -> Result<Session> {
        let idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner).as_mut().and_then(Vec::pop);
        match idle {
            Some(session) => Ok(session),
            None => Ok(Session::Sqlite(self.file.open_for_reading()?)),
        }
    }

    fn give_back(&self, session: Session) {
        let mut idle = self.idle.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(idle) = idle.as_mut().filter(|idle| idle.len() < IDLE_READERS) {
            idle.push(session);
        }
    }
}

fn run_in_snapshot<I: Sync, T: Send>(
    session: &mut Session,
    input: &I,
    work: impl for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Sync,
) -> Result<T> {
    run_now(Box::pin(async {
        session.execute("BEGIN", &[]).await?;
        let result = work(session, input).await?;
        session.execute("COMMIT", &[]).await?;
        Ok(result)
    }))
}

#[cfg(test)]
mod tests;
