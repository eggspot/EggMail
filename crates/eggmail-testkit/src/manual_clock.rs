use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::Clock;
use time::OffsetDateTime;

#[derive(Debug)]
pub struct ManualClock {
    time: Mutex<Time>,
}

#[derive(Debug)]
struct Time {
    now: OffsetDateTime,
    monotonic: Duration,
}

impl ManualClock {
    pub fn starting_at(now: OffsetDateTime) -> Self {
        Self { time: Mutex::new(Time { now, monotonic: Duration::from_secs(1) }) }
    }

    pub fn advance(&self, by: Duration) {
        let mut time = self.lock();
        time.now += by;
        time.monotonic += by;
    }

    pub fn set_wall_clock(&self, now: OffsetDateTime) {
        self.lock().now = now;
    }

    fn lock(&self) -> MutexGuard<'_, Time> {
        self.time.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Clock for ManualClock {
    fn now(&self) -> OffsetDateTime {
        self.lock().now
    }

    fn monotonic(&self) -> Duration {
        self.lock().monotonic
    }
}
