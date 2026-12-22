use std::time::Duration;

use super::{PoolHistory, PoolSample, PostgresPressure};
use crate::options::PostgresOptions;

const SECOND: Duration = Duration::from_secs(1);
const LONG: Duration = Duration::from_secs(10_000 * 24 * 60 * 60);

fn history(window: Duration, interval: Duration) -> PoolHistory {
    PoolHistory::new(&PostgresOptions {
        pressure_window: window,
        pressure_sample_interval: interval,
        pressure_waiting_percent: 50,
        ..PostgresOptions::default()
    })
}

fn sample(at: Duration, waiting: usize) -> PoolSample {
    PoolSample { at, waiting, in_use: 4, max: 8, timeouts: 0 }
}

fn measured(window: Duration, interval: Duration, samples: usize, with_waiters: usize) -> PostgresPressure {
    let history = history(window, interval);
    let mut at = Duration::ZERO;
    for number in 0..samples {
        at += interval;
        history.add(sample(at, usize::from(number < with_waiters)));
    }

    history.measure(0, at)
}

#[test]
fn waiting_in_half_of_enough_samples_is_worth_a_warning() {
    for (window, interval, samples, with_waiters, percent, is_advisory) in [
        (60 * SECOND, SECOND, 40, 20, 50.0, true),
        (60 * SECOND, SECOND, 40, 19, 47.5, false),
        (60 * SECOND, SECOND, 19, 19, 100.0, false),
        (60 * SECOND, SECOND, 20, 20, 100.0, true),
        (60 * SECOND, 10 * SECOND, 2, 2, 100.0, false),
        (60 * SECOND, 10 * SECOND, 3, 3, 100.0, true),
        (2100 * SECOND, SECOND, 2001, 1000, 50.0, false),
        (60 * SECOND, LONG, 1, 1, 100.0, true),
    ] {
        let pressure = measured(window, interval, samples, with_waiters);
        let case = format!("{with_waiters} of {samples} samples every {interval:?}");
        assert_eq!(pressure.samples, samples, "{case}");
        assert!((pressure.waiting_percent - percent).abs() < 0.01, "{case}: {}", pressure.waiting_percent);
        assert_eq!(pressure.is_advisory, is_advisory, "{case}");
    }
}

#[test]
fn one_request_that_gave_up_waiting_is_a_warning_at_once() {
    let history = history(60 * SECOND, SECOND);
    history.add(PoolSample { timeouts: 1, ..sample(SECOND, 0) });
    let pressure = history.measure(3, SECOND);
    assert_eq!((pressure.timeouts, pressure.waiting_requests), (1, 3));
    assert!(pressure.is_advisory);
    assert!(!history.measure(0, 62 * SECOND).is_advisory);
}

#[test]
fn only_samples_in_the_window_count_and_the_latest_one_gives_the_sizes() {
    let history = history(60 * SECOND, SECOND);
    history.add(sample(SECOND, 5));
    history.add(PoolSample { in_use: 7, max: 9, ..sample(100 * SECOND, 0) });
    let expected = PostgresPressure { connections_in_use: 7, max_pool_size: 9, samples: 1, ..Default::default() };
    assert_eq!(history.measure(0, 101 * SECOND), expected);
    assert_eq!(history.measure(0, 500 * SECOND), PostgresPressure::default());
}
