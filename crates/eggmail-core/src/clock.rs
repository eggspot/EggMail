use std::sync::LazyLock;
use std::time::{Duration, Instant};

use time::OffsetDateTime;

pub trait Clock: Send + Sync {
    fn now(&self) -> OffsetDateTime;

    fn monotonic(&self) -> Duration;

    fn elapsed_since(&self, start: Duration) -> Duration {
        self.monotonic().saturating_sub(start)
    }
}

#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

static PROCESS_START: LazyLock<Instant> = LazyLock::new(Instant::now);

impl Clock for SystemClock {
    fn now(&self) -> OffsetDateTime {
        OffsetDateTime::now_utc()
    }

    fn monotonic(&self) -> Duration {
        PROCESS_START.elapsed()
    }
}
