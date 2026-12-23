use std::time::Duration;

use tokio::time::{Instant, sleep_until};

const MOST_BACKLOG: Duration = Duration::from_secs(1);

#[derive(Debug)]
pub(crate) struct Pace {
    interval: Duration,
    next: Instant,
}

impl Pace {
    pub(crate) fn new(messages_per_second: f64, connections: usize, index: usize) -> Self {
        let interval = Duration::from_secs_f64(connections as f64 / messages_per_second);
        Self { interval, next: Instant::now() + interval.mul_f64(index as f64 / connections as f64) }
    }

    pub(crate) async fn wait(&mut self) {
        sleep_until(self.next).await;
        let oldest_backlog = Instant::now().checked_sub(MOST_BACKLOG).unwrap_or(self.next);
        self.next = (self.next + self.interval).max(oldest_backlog);
    }
}
