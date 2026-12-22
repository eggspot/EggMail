use std::collections::VecDeque;
use std::sync::{Mutex, MutexGuard, PoisonError};

use tokio::sync::Notify;

use crate::metrics;

const CAPACITY: usize = 4096;
const BATCH_SIZE: usize = 512;

pub(crate) struct ExportQueue<T> {
    signal: &'static str,
    waiting: Mutex<VecDeque<T>>,
    full_batch: Notify,
}

impl<T> ExportQueue<T> {
    pub(crate) fn new(signal: &'static str) -> Self {
        Self { signal, waiting: Mutex::default(), full_batch: Notify::new() }
    }

    pub(crate) fn signal(&self) -> &'static str {
        self.signal
    }

    pub(crate) fn add(&self, item: T) {
        let mut waiting = self.lock();
        if waiting.len() == CAPACITY {
            metrics::DROPPED.add_for(&[self.signal], 1);
            return;
        }

        waiting.push_back(item);
        if waiting.len() >= BATCH_SIZE {
            self.full_batch.notify_one();
        }
    }

    pub(crate) fn take_batch(&self) -> Option<Vec<T>> {
        let mut waiting = self.lock();
        let size = waiting.len().min(BATCH_SIZE);
        (size > 0).then(|| waiting.drain(..size).collect())
    }

    pub(crate) async fn has_full_batch(&self) {
        self.full_batch.notified().await;
    }

    fn lock(&self) -> MutexGuard<'_, VecDeque<T>> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests;
