use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use super::errors::ApiError;

const RETRY_AFTER: Duration = Duration::from_secs(1);

pub struct SendBudget {
    max_bytes: u64,
    reserved: AtomicU64,
}

pub struct Reservation<'b> {
    budget: &'b SendBudget,
    bytes: u64,
}

impl SendBudget {
    pub fn new(max_bytes: u64) -> Self {
        Self { max_bytes, reserved: AtomicU64::new(0) }
    }

    pub fn reserved(&self) -> u64 {
        self.reserved.load(Ordering::Relaxed)
    }

    pub fn reserve(&self, bytes: u64) -> Result<Reservation<'_>, ApiError> {
        let before = self.reserved.fetch_add(bytes, Ordering::Relaxed);
        let reservation = Reservation { budget: self, bytes };
        let is_idle = before == 0;
        if is_idle || before.saturating_add(bytes) <= self.max_bytes {
            return Ok(reservation);
        }

        Err(ApiError::rate_limited("The server is busy accepting other messages. Retry shortly.", RETRY_AFTER))
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.budget.reserved.fetch_sub(self.bytes, Ordering::Relaxed);
    }
}
