use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crate::metrics;

pub(crate) const COMMIT_SAMPLES: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct WriterTotals {
    pub batches: u64,
    pub commands: u64,
    pub failed_batches: u64,
    pub largest_batch: u64,
}

#[derive(Debug, Clone, Copy)]
struct Commit {
    at: Duration,
    took: Duration,
}

pub(crate) struct WriterActivity {
    file: String,
    deep_queue: usize,
    batches: AtomicU64,
    commands: AtomicU64,
    failed_batches: AtomicU64,
    largest_batch: AtomicU64,
    deep_since: Mutex<Option<Duration>>,
    commits: Mutex<VecDeque<Commit>>,
}

impl WriterActivity {
    pub(crate) fn new(file: String, deep_queue: usize) -> Self {
        Self {
            file,
            deep_queue,
            batches: AtomicU64::new(0),
            commands: AtomicU64::new(0),
            failed_batches: AtomicU64::new(0),
            largest_batch: AtomicU64::new(0),
            deep_since: Mutex::new(None),
            commits: Mutex::default(),
        }
    }

    pub(crate) fn totals(&self) -> WriterTotals {
        WriterTotals {
            batches: self.batches.load(Ordering::Relaxed),
            commands: self.commands.load(Ordering::Relaxed),
            failed_batches: self.failed_batches.load(Ordering::Relaxed),
            largest_batch: self.largest_batch.load(Ordering::Relaxed),
        }
    }

    pub(crate) fn record_waiting(&self, waiting: usize, now: Duration) {
        let mut deep_since = self.deep_since.lock().unwrap_or_else(PoisonError::into_inner);
        if waiting < self.deep_queue {
            *deep_since = None;
        } else {
            deep_since.get_or_insert(now);
        }
    }

    pub(crate) fn deep_since(&self) -> Option<Duration> {
        *self.deep_since.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn record_batch(&self, commands: usize, took: Duration, now: Duration) {
        let size = commands as u64;
        self.batches.fetch_add(1, Ordering::Relaxed);
        self.commands.fetch_add(size, Ordering::Relaxed);
        self.largest_batch.fetch_max(size, Ordering::Relaxed);
        let mut commits = self.commits.lock().unwrap_or_else(PoisonError::into_inner);
        if commits.len() == COMMIT_SAMPLES {
            commits.pop_front();
        }

        commits.push_back(Commit { at: now, took });
        metrics::COMMIT_DURATION.record_for(&[&self.file], took.as_secs_f64());
        metrics::WRITER_BATCH_SIZE.record_for(&[&self.file], commands as f64);
    }

    pub(crate) fn record_failed_batch(&self) {
        self.failed_batches.fetch_add(1, Ordering::Relaxed);
        metrics::WRITER_BATCH_FAILURES.add_for(&[&self.file], 1);
    }

    pub(crate) fn last_commit(&self) -> Option<Duration> {
        self.commits.lock().unwrap_or_else(PoisonError::into_inner).back().map(|commit| commit.took)
    }

    pub(crate) fn commits_since(&self, since: Duration) -> Vec<Duration> {
        let commits = self.commits.lock().unwrap_or_else(PoisonError::into_inner);
        commits.iter().rev().take_while(|commit| commit.at >= since).map(|commit| commit.took).collect()
    }
}
