use std::collections::VecDeque;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use crate::options::{MAX_PRESSURE_SAMPLES, PostgresOptions};

const MIN_SAMPLES: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PostgresPressure {
    pub waiting_requests: usize,
    pub connections_in_use: usize,
    pub max_pool_size: usize,
    pub waiting_percent: f64,
    pub samples: usize,
    pub timeouts: u64,
    pub is_advisory: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PoolSample {
    pub(crate) at: Duration,
    pub(crate) waiting: usize,
    pub(crate) in_use: usize,
    pub(crate) max: usize,
    pub(crate) timeouts: u64,
}

pub(crate) struct PoolHistory {
    window: Duration,
    waiting_percent: f64,
    capacity: usize,
    samples: Mutex<VecDeque<PoolSample>>,
}

impl PoolHistory {
    pub(crate) fn new(options: &PostgresOptions) -> Self {
        let interval = options.pressure_sample_interval.as_secs_f64().max(1.0);
        let in_window = (options.pressure_window.as_secs_f64() / interval).ceil() as usize;
        Self {
            window: options.pressure_window,
            waiting_percent: f64::from(options.pressure_waiting_percent),
            capacity: in_window.clamp(1, MAX_PRESSURE_SAMPLES),
            samples: Mutex::default(),
        }
    }

    pub(crate) fn add(&self, sample: PoolSample) {
        let mut samples = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        if samples.len() > self.capacity {
            samples.pop_front();
        }

        samples.push_back(sample);
    }

    pub(crate) fn measure(&self, waiting_now: usize, now: Duration) -> PostgresPressure {
        let since = now.saturating_sub(self.window);
        let samples = self.samples.lock().unwrap_or_else(PoisonError::into_inner);
        let recent: Vec<&PoolSample> =
            samples.iter().filter(|sample| (since..=now).contains(&sample.at)).collect();
        let with_waiters = recent.iter().filter(|sample| sample.waiting > 0).count();
        let waiting_percent =
            if recent.is_empty() { 0.0 } else { 100.0 * with_waiters as f64 / recent.len() as f64 };
        let timeouts = recent.iter().map(|sample| sample.timeouts).sum();
        let enough = recent.len() >= MIN_SAMPLES.min((self.capacity / 2).max(1));
        let latest = recent.last();
        PostgresPressure {
            waiting_requests: waiting_now,
            connections_in_use: latest.map_or(0, |sample| sample.in_use),
            max_pool_size: latest.map_or(0, |sample| sample.max),
            waiting_percent: (waiting_percent * 10.0).round() / 10.0,
            samples: recent.len(),
            timeouts,
            is_advisory: timeouts > 0 || (enough && waiting_percent >= self.waiting_percent),
        }
    }
}

#[cfg(test)]
mod tests;
