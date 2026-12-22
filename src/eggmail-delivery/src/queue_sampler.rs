use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::{Clock, LogLevel, MtaLog};
use eggmail_storage::Storage;
use eggmail_storage::records::QueueStatistics;

use crate::metrics;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QueueReading {
    pub queued: i64,
    pub deferred: i64,
    pub leased: i64,
    pub oldest_due_age: Duration,
    pub spool_bytes: i64,
    pub sample_age: Duration,
}

struct Sample {
    statistics: QueueStatistics,
    taken_at: Duration,
}

#[derive(Default)]
struct State {
    latest: Option<Sample>,
    is_failing: bool,
}

pub struct QueueSampler {
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    state: Mutex<State>,
}

impl QueueSampler {
    pub fn new(storage: Arc<Storage>, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        Self { storage, clock, log, state: Mutex::default() }
    }

    pub async fn run(&self, interval: Duration) -> Infallible {
        loop {
            self.sample_once().await;
            tokio::time::sleep(interval).await;
        }
    }

    pub async fn sample_once(&self) {
        match self.storage.queue.statistics().await {
            Ok(statistics) => {
                let latest = Some(Sample { statistics, taken_at: self.clock.monotonic() });
                *self.lock() = State { latest, is_failing: false };
            }
            Err(error) => {
                metrics::QUEUE_SAMPLE_FAILURES.add(1);
                let was_failing = std::mem::replace(&mut self.lock().is_failing, true);
                if !was_failing {
                    let message = "could not sample the queue for the metrics; the gauges keep their last values \
                        until it works again";
                    self.log.write(LogLevel::Warning, "delivery", message, Some(&error));
                }
            }
        }
    }

    pub fn reading(&self) -> Option<QueueReading> {
        let state = self.lock();
        let Sample { statistics, taken_at } = state.latest.as_ref()?;
        let now = self.clock.now();
        let overdue = statistics.oldest_due_at.and_then(|due_at| Duration::try_from(now - due_at).ok());
        Some(QueueReading {
            queued: statistics.queued,
            deferred: statistics.deferred,
            leased: statistics.leased,
            oldest_due_age: overdue.unwrap_or_default(),
            spool_bytes: statistics.spool_bytes,
            sample_age: self.clock.elapsed_since(*taken_at),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
