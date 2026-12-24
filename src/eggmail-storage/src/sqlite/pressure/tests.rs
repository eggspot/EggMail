use std::time::Duration;

use super::{MIN_COMMIT_SAMPLES, SqlitePressure, measure};
use crate::options::SqliteOptions;
use crate::sqlite::activity::{COMMIT_SAMPLES, WriterActivity};

const START: Duration = Duration::from_secs(1000);
const DEEP: usize = 1500;

fn activity() -> WriterActivity {
    WriterActivity::new("queue.db".to_owned(), SqliteOptions::default().pressure_queue_depth)
}

fn pressure(activity: &WriterActivity, waiting: usize, now: Duration) -> SqlitePressure {
    measure([(waiting, activity)], &SqliteOptions::default(), now)
}

fn commit(activity: &WriterActivity, count: usize, milliseconds: u64, at: Duration) {
    for _ in 0..count {
        activity.record_batch(1, Duration::from_millis(milliseconds), at);
    }
}

fn seconds(seconds: u64) -> Duration {
    Duration::from_secs(seconds)
}

#[test]
fn an_idle_writer_has_no_pressure() {
    assert_eq!(pressure(&activity(), 0, START), SqlitePressure::default());
}

#[test]
fn a_deep_queue_is_pressure_only_after_it_stayed_deep() {
    let activity = activity();
    activity.record_waiting(DEEP, START);
    activity.record_waiting(1200, START + seconds(100));
    for (after, is_advisory) in [(299, false), (300, true), (3600, true)] {
        let pressure = pressure(&activity, 1300, START + seconds(after));
        assert_eq!(pressure.waiting_commands, 1300);
        assert_eq!(pressure.queue_deep_for, seconds(after));
        assert_eq!(pressure.is_advisory, is_advisory, "after {after} seconds");
    }
}

#[test]
fn a_queue_that_was_short_in_between_starts_over() {
    let activity = activity();
    activity.record_waiting(DEEP, START);
    activity.record_waiting(999, START + seconds(200));
    activity.record_waiting(DEEP, START + seconds(250));
    let pressure = pressure(&activity, DEEP, START + seconds(400));
    assert_eq!((pressure.queue_deep_for, pressure.is_advisory), (seconds(150), false));
}

#[test]
fn a_queue_that_is_short_by_now_is_not_deep() {
    let activity = activity();
    activity.record_waiting(DEEP, START);
    let pressure = pressure(&activity, 3, START + seconds(1000));
    assert_eq!((pressure.queue_deep_for, pressure.is_advisory), (Duration::ZERO, false));
}

#[test]
fn slow_commits_are_pressure_when_the_99th_percentile_is_slow() {
    let activity = activity();
    commit(&activity, 98, 2, START);
    commit(&activity, 1, 400, START);
    commit(&activity, 1, 150, START);
    let pressure = pressure(&activity, 0, START);
    assert_eq!((pressure.commit_samples, pressure.commit_p99), (100, Duration::from_millis(150)));
    assert!(pressure.is_advisory);
}

#[test]
fn commits_before_the_window_do_not_count() {
    let activity = activity();
    commit(&activity, 50, 500, START);
    commit(&activity, 30, 1, START + seconds(300));
    let pressure = pressure(&activity, 0, START + seconds(301));
    assert_eq!((pressure.commit_samples, pressure.commit_p99), (30, Duration::from_millis(1)));
    assert!(!pressure.is_advisory);
}

#[test]
fn a_few_slow_commits_say_nothing() {
    let activity = activity();
    commit(&activity, MIN_COMMIT_SAMPLES - 1, 900, START);
    assert_eq!(pressure(&activity, 0, START), SqlitePressure::default());
}

#[test]
fn only_the_newest_commits_are_kept() {
    let activity = activity();
    commit(&activity, COMMIT_SAMPLES, 500, START);
    commit(&activity, COMMIT_SAMPLES, 1, START);
    let pressure = pressure(&activity, 0, START);
    assert_eq!((pressure.commit_samples, pressure.commit_p99), (COMMIT_SAMPLES, Duration::from_millis(1)));
}

#[test]
fn the_deepest_queue_and_the_slowest_file_are_reported() {
    let (fast, slow) = (activity(), activity());
    commit(&fast, 40, 1, START);
    commit(&slow, 40, 20, START);
    let pressure = measure([(700, &fast), (5, &slow)], &SqliteOptions::default(), START);
    assert_eq!((pressure.waiting_commands, pressure.commit_p99), (700, Duration::from_millis(20)));
    assert!(!pressure.is_advisory);
}
