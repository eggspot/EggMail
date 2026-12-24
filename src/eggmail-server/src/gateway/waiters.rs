#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::timeout;
use uuid::Uuid;

#[derive(Default)]
pub struct Waiters(Mutex<Turns>);

#[derive(Default)]
struct Turns {
    by_link: HashMap<Uuid, Arc<Signal>>,
    is_closed: bool,
}

#[derive(Default)]
struct Signal {
    woken: Notify,
    is_over: AtomicBool,
}

pub struct Turn<'w> {
    waiters: &'w Waiters,
    link_id: Uuid,
    signal: Arc<Signal>,
}

impl Signal {
    fn end(&self) {
        self.is_over.store(true, Ordering::SeqCst);
        self.woken.notify_one();
    }
}

impl Waiters {
    pub fn take_turn(&self, link_id: Uuid) -> Turn<'_> {
        let signal = Arc::new(Signal::default());
        let mut turns = self.lock();
        if turns.is_closed {
            signal.end();
        } else if let Some(earlier) = turns.by_link.insert(link_id, Arc::clone(&signal)) {
            earlier.end();
        }

        Turn { waiters: self, link_id, signal }
    }

    pub fn wake(&self, link_id: Uuid) {
        if let Some(signal) = self.lock().by_link.get(&link_id) {
            signal.woken.notify_one();
        }
    }

    pub fn end(&self, link_id: Uuid) {
        if let Some(signal) = self.lock().by_link.remove(&link_id) {
            signal.end();
        }
    }

    pub fn close(&self) {
        let mut turns = self.lock();
        turns.is_closed = true;
        for (_, signal) in turns.by_link.drain() {
            signal.end();
        }
    }

    fn lock(&self) -> MutexGuard<'_, Turns> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Turn<'_> {
    pub fn is_over(&self) -> bool {
        self.signal.is_over.load(Ordering::SeqCst)
    }

    pub async fn woken_within(&self, longest: Duration) -> bool {
        timeout(longest, self.signal.woken.notified()).await.is_ok()
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        let mut turns = self.waiters.lock();
        if turns.by_link.get(&self.link_id).is_some_and(|current| Arc::ptr_eq(current, &self.signal)) {
            turns.by_link.remove(&self.link_id);
        }
    }
}
