use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

#[derive(Debug, Default)]
pub(crate) struct Tally {
    accepted: AtomicU64,
    failed: AtomicU64,
    rejected: AtomicU64,
    connection_errors: AtomicU64,
    session_limit_closes: AtomicU64,
    accepted_bytes: AtomicU64,
    latencies: Mutex<Latencies>,
}

#[derive(Debug, Default)]
struct Latencies {
    all: Vec<Duration>,
    recent: Vec<Duration>,
}

fn add(counter: &AtomicU64, amount: u64) -> u64 {
    counter.fetch_add(amount, Ordering::Relaxed) + amount
}

fn read(counter: &AtomicU64) -> u64 {
    counter.load(Ordering::Relaxed)
}

impl Tally {
    pub(crate) fn count_accepted(&self, bytes: usize, latency: Duration) {
        add(&self.accepted, 1);
        add(&self.accepted_bytes, bytes as u64);
        let mut latencies = self.latencies();
        latencies.all.push(latency);
        latencies.recent.push(latency);
    }

    pub(crate) fn count_rejected(&self) -> u64 {
        add(&self.failed, 1);
        add(&self.rejected, 1)
    }

    pub(crate) fn count_connection_error(&self) {
        add(&self.failed, 1);
        add(&self.connection_errors, 1);
    }

    pub(crate) fn count_session_limit_close(&self) {
        add(&self.session_limit_closes, 1);
    }

    pub(crate) fn accepted(&self) -> u64 {
        read(&self.accepted)
    }

    pub(crate) fn accepted_bytes(&self) -> u64 {
        read(&self.accepted_bytes)
    }

    pub(crate) fn failed(&self) -> u64 {
        read(&self.failed)
    }

    pub(crate) fn rejected(&self) -> u64 {
        read(&self.rejected)
    }

    pub(crate) fn connection_errors(&self) -> u64 {
        read(&self.connection_errors)
    }

    pub(crate) fn session_limit_closes(&self) -> u64 {
        read(&self.session_limit_closes)
    }

    pub(crate) fn all_latencies(&self) -> SortedLatencies {
        SortedLatencies::of(self.latencies().all.clone())
    }

    pub(crate) fn take_recent_latencies(&self) -> SortedLatencies {
        let recent = std::mem::take(&mut self.latencies().recent);
        SortedLatencies::of(recent)
    }

    fn latencies(&self) -> MutexGuard<'_, Latencies> {
        self.latencies.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

pub(crate) struct SortedLatencies(Vec<Duration>);

impl SortedLatencies {
    fn of(mut latencies: Vec<Duration>) -> Self {
        latencies.sort_unstable();
        Self(latencies)
    }

    pub(crate) fn count(&self) -> usize {
        self.0.len()
    }

    pub(crate) fn milliseconds_at(&self, share: f64) -> f64 {
        let Some(last) = self.0.len().checked_sub(1) else {
            return 0.0;
        };
        let index = (self.0.len() as f64 * share) as usize;
        crate::machine::rounded(self.0[index.min(last)].as_secs_f64() * 1000.0, 3)
    }
}
