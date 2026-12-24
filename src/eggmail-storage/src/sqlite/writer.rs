use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::thread;
use std::time::{Duration, Instant};

use eggmail_core::Clock;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

use super::activity::WriterActivity;
use super::file::SqliteFile;
use crate::engine::{Session, Work};
use crate::error::{Result, StorageError};
use crate::options::{SqliteOptions, SqliteSyncMode};

pub(crate) trait Command: Send {
    fn is_exclusive(&self) -> bool;

    fn run(&mut self, session: &mut Session) -> Result<()>;

    fn finish(self: Box<Self>, result: Result<()>);
}

struct WorkCommand<I, T, F> {
    input: I,
    work: F,
    is_exclusive: bool,
    result: Option<T>,
    reply: oneshot::Sender<Result<T>>,
}

impl<I, T, F> Command for WorkCommand<I, T, F>
where
    I: Send + Sync,
    T: Send,
    F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send,
{
    fn is_exclusive(&self) -> bool {
        self.is_exclusive
    }

    fn run(&mut self, session: &mut Session) -> Result<()> {
        self.result = Some(run_now((self.work)(session, &self.input))?);
        Ok(())
    }

    fn finish(self: Box<Self>, result: Result<()>) {
        let missing = || StorageError::failed("A SQLite command finished without a result.");
        let Self { result: answer, reply, .. } = *self;
        let _ = reply.send(result.and_then(|()| answer.ok_or_else(missing)));
    }
}

pub(crate) fn run_now<T>(mut work: Work<'_, T>) -> Result<T> {
    match work.as_mut().poll(&mut Context::from_waker(Waker::noop())) {
        Poll::Ready(result) => result,
        Poll::Pending => Err(StorageError::failed("A SQLite command waited for something else than SQLite.")),
    }
}

struct Submitted {
    command: Box<dyn Command>,
    slot: OwnedSemaphorePermit,
}

pub(crate) struct Writer {
    name: String,
    capacity: usize,
    slots: Arc<Semaphore>,
    commands: Mutex<Option<Sender<Submitted>>>,
    thread: Mutex<Option<thread::JoinHandle<()>>>,
    activity: Arc<WriterActivity>,
}

impl Writer {
    pub(crate) async fn start(file: &SqliteFile, options: &SqliteOptions, clock: Arc<dyn Clock>) -> Result<Self> {
        let (commands, waiting) = channel();
        let (opened, is_open) = oneshot::channel();
        let slots = Arc::new(Semaphore::new(options.writer_queue_capacity));
        let activity = Arc::new(WriterActivity::new(file.name(), options.pressure_queue_depth));
        let batching = Batching {
            max_batch: options.writer_max_batch,
            window: if file.sync == SqliteSyncMode::Full { options.writer_batch_window } else { Duration::ZERO },
        };
        let writer = Self {
            name: file.name(),
            capacity: options.writer_queue_capacity,
            slots: Arc::clone(&slots),
            commands: Mutex::new(Some(commands)),
            thread: Mutex::new(None),
            activity: Arc::clone(&activity),
        };
        let file = file.clone();
        let capacity = options.writer_queue_capacity;
        let running = thread::Builder::new()
            .name(format!("eggmail-sqlite-{}", file.part.name()))
            .spawn(move || match file.open_for_writing() {
                Ok(session) => {
                    let _ = opened.send(Ok(()));
                    let session = Session::Sqlite(session);
                    WriterThread { session, waiting, batching, activity, slots, capacity, clock }.run();
                }
                Err(error) => {
                    let _ = opened.send(Err(error));
                }
            })
            .map_err(|error| StorageError::failed("A SQLite writer thread cannot start.").caused_by(error))?;
        *writer.thread.lock().unwrap_or_else(PoisonError::into_inner) = Some(running);
        is_open.await.unwrap_or_else(|_| Err(writer.closed()))?;
        Ok(writer)
    }

    pub(crate) async fn run<I, T, F>(&self, input: I, work: F, is_exclusive: bool) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + 'static,
    {
        let slot = Arc::clone(&self.slots).acquire_owned().await.map_err(|_| self.closed())?;
        let (reply, answer) = oneshot::channel();
        let command = Box::new(WorkCommand { input, work, is_exclusive, result: None, reply });
        self.submit(Submitted { command, slot })?;
        answer.await.unwrap_or_else(|_| Err(self.closed()))
    }

    pub(crate) fn waiting(&self) -> usize {
        self.capacity.saturating_sub(self.slots.available_permits())
    }

    pub(crate) fn activity(&self) -> &WriterActivity {
        &self.activity
    }

    pub(crate) async fn close(&self) {
        self.slots.close();
        self.commands.lock().unwrap_or_else(PoisonError::into_inner).take();
        let running = self.thread.lock().unwrap_or_else(PoisonError::into_inner).take();
        if let Some(running) = running {
            let _ = tokio::task::spawn_blocking(move || running.join()).await;
        }
    }

    fn submit(&self, submitted: Submitted) -> Result<()> {
        let commands = self.commands.lock().unwrap_or_else(PoisonError::into_inner);
        let sender = commands.as_ref().ok_or_else(|| self.closed())?;
        sender.send(submitted).map_err(|_| self.closed())
    }

    fn closed(&self) -> StorageError {
        StorageError::unavailable(format!("The {} writer is closed.", self.name))
    }
}

struct Batching {
    max_batch: usize,
    window: Duration,
}

struct WriterThread {
    session: Session,
    waiting: Receiver<Submitted>,
    batching: Batching,
    activity: Arc<WriterActivity>,
    slots: Arc<Semaphore>,
    capacity: usize,
    clock: Arc<dyn Clock>,
}

impl WriterThread {
    fn run(mut self) {
        let mut carried = None;
        while let Some(first) = carried.take().or_else(|| self.waiting.recv().ok().map(taken)) {
            if first.is_exclusive() {
                self.run_exclusive(first);
                continue;
            }

            let mut batch = vec![first];
            let deadline = Instant::now() + self.batching.window;
            while batch.len() < self.batching.max_batch {
                match self.next_before(deadline) {
                    Some(next) if next.is_exclusive() => {
                        carried = Some(next);
                        break;
                    }
                    Some(next) => batch.push(next),
                    None => break,
                }
            }

            let still_waiting = self.capacity.saturating_sub(self.slots.available_permits());
            self.activity.record_waiting(still_waiting, self.clock.monotonic());
            self.run_batch(batch);
        }
    }

    fn next_before(&self, deadline: Instant) -> Option<Box<dyn Command>> {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return self.waiting.try_recv().ok().map(taken);
        }

        match self.waiting.recv_timeout(remaining) {
            Ok(submitted) => Some(taken(submitted)),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => None,
        }
    }

    fn run_batch(&mut self, mut batch: Vec<Box<dyn Command>>) {
        if self.run_in_transaction(&mut batch).is_ok() {
            for command in batch {
                command.finish(Ok(()));
            }

            return;
        }

        self.activity.record_failed_batch();
        for command in batch {
            let mut alone = vec![command];
            let result = self.run_in_transaction(&mut alone);
            for command in alone {
                command.finish(result.clone());
            }
        }
    }

    fn run_in_transaction(&mut self, commands: &mut [Box<dyn Command>]) -> Result<()> {
        let result = self.try_in_transaction(commands);
        if let (Err(_), Some(session)) = (&result, self.session.as_sqlite()) {
            session.roll_back();
        }

        result
    }

    fn try_in_transaction(&mut self, commands: &mut [Box<dyn Command>]) -> Result<()> {
        self.control(|session| session.begin())?;
        for command in commands.iter_mut() {
            run_guarded(command.as_mut(), &mut self.session)?;
        }

        let started = self.clock.monotonic();
        self.control(|session| session.commit())?;
        let now = self.clock.monotonic();
        self.activity.record_batch(commands.len(), now.saturating_sub(started), now);
        Ok(())
    }

    fn run_exclusive(&mut self, mut command: Box<dyn Command>) {
        let result = run_guarded(command.as_mut(), &mut self.session);
        command.finish(result);
    }

    fn control(&mut self, run: impl FnOnce(&mut super::session::SqliteSession) -> Result<()>) -> Result<()> {
        self.session.as_sqlite().map_or(Ok(()), run)
    }
}

fn taken(submitted: Submitted) -> Box<dyn Command> {
    drop(submitted.slot);
    submitted.command
}

fn run_guarded(command: &mut dyn Command, session: &mut Session) -> Result<()> {
    catch_unwind(AssertUnwindSafe(|| command.run(session)))
        .unwrap_or_else(|_| Err(StorageError::failed("A storage command stopped unexpectedly.")))
}

#[cfg(test)]
mod tests;
