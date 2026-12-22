use std::sync::Arc;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::time::Duration;

use eggmail_policy::destination_throttle::{ThrottleDenial, ThrottleSnapshot};
use eggmail_policy::{DestinationThrottle, ThrottleLease, ThrottleLimits, ThrottleOptions, ThrottleSignal};
use eggmail_testkit::{ManualClock, Random};

use crate::support::{HOUR, MINUTE, NOW, SECOND, clock, on_threads};

const GMAIL: &str = "gmail.com";

fn limits(connections: u32, messages_per_minute: f64) -> ThrottleLimits {
    ThrottleLimits { connections, messages_per_minute }
}

fn options(ceiling: ThrottleLimits, initial: ThrottleLimits) -> ThrottleOptions {
    ThrottleOptions { ceiling, initial, successes_per_increase: 5, ..ThrottleOptions::default() }
}

fn at_full_speed(connections: u32, messages_per_minute: f64) -> ThrottleOptions {
    let ceiling = limits(connections, messages_per_minute);
    options(ceiling, ceiling)
}

fn throttle(options: ThrottleOptions) -> (Arc<DestinationThrottle>, Arc<ManualClock>) {
    let clock = clock();
    (DestinationThrottle::new(clock.clone(), options).expect("valid options"), clock)
}

fn take(throttle: &Arc<DestinationThrottle>, destination: &str) -> ThrottleLease {
    throttle.acquire(destination).unwrap_or_else(|refused| panic!("{destination} was refused: {refused:?}"))
}

fn denial(throttle: &Arc<DestinationThrottle>, destination: &str) -> (ThrottleDenial, Duration) {
    let refused = throttle.acquire(destination).err().expect("refused");
    (refused.denial, refused.retry_after)
}

fn snapshot(throttle: &DestinationThrottle, destination: &str) -> ThrottleSnapshot {
    throttle.snapshot(destination).expect("tracked")
}

fn report(throttle: &DestinationThrottle, signal: ThrottleSignal, times: usize) {
    for _ in 0..times {
        throttle.report(GMAIL, signal);
    }
}

fn assert_limits(throttle: &DestinationThrottle, connections: u32, messages_per_minute: f64) {
    let current = snapshot(throttle, GMAIL).limits;
    assert_eq!(current.connections, connections);
    assert!((current.messages_per_minute - messages_per_minute).abs() < 0.001, "{current:?}");
}

#[test]
fn connections_are_limited_until_one_is_given_back() {
    let (throttle, _) = throttle(at_full_speed(3, 120.0));
    let mut leases: Vec<ThrottleLease> = (0..3).map(|_| take(&throttle, GMAIL)).collect();
    let (reason, retry_after) = denial(&throttle, GMAIL);
    assert_eq!(reason, ThrottleDenial::ConnectionLimit);
    assert!(!retry_after.is_zero());
    leases.pop();
    leases.push(take(&throttle, GMAIL));
    assert_eq!(snapshot(&throttle, GMAIL).connections_in_use, 3);
}

#[test]
fn bursts_are_limited_and_the_allowance_comes_back_over_time() {
    let (throttle, clock) = throttle(at_full_speed(1_000, 60.0));
    let _leases: Vec<ThrottleLease> = (0..10).map(|_| take(&throttle, GMAIL)).collect();
    let (reason, retry_after) = denial(&throttle, GMAIL);
    assert_eq!(reason, ThrottleDenial::RateLimit);
    assert!(retry_after.abs_diff(SECOND) < Duration::from_millis(10), "{retry_after:?}");
    clock.advance(SECOND / 2);
    let (_, retry_after) = denial(&throttle, GMAIL);
    assert!(retry_after.abs_diff(SECOND / 2) < Duration::from_millis(10), "{retry_after:?}");
    clock.advance(SECOND / 2 + Duration::from_millis(1));
    let _next = take(&throttle, GMAIL);
    assert_eq!(denial(&throttle, GMAIL).0, ThrottleDenial::RateLimit);
}

#[test]
fn a_long_pause_saves_up_no_more_than_one_burst() {
    let (throttle, clock) = throttle(at_full_speed(1_000, 60.0));
    drop(take(&throttle, GMAIL));
    clock.advance(Duration::from_secs(10 * 60));
    let leases: Vec<ThrottleLease> = std::iter::from_fn(|| throttle.acquire(GMAIL).ok()).collect();
    assert_eq!(leases.len(), 10);
}

#[test]
fn setting_the_wall_clock_back_changes_nothing() {
    let (throttle, clock) = throttle(at_full_speed(1_000, 60.0));
    let _leases: Vec<ThrottleLease> = (0..10).map(|_| take(&throttle, GMAIL)).collect();
    clock.set_wall_clock(NOW - HOUR);
    assert_eq!(denial(&throttle, GMAIL).0, ThrottleDenial::RateLimit);
    clock.advance(2 * SECOND);
    let _next = take(&throttle, GMAIL);
}

#[test]
fn a_throttled_destination_is_halved_down_to_the_floor() {
    let (throttle, clock) = throttle(at_full_speed(8, 120.0));
    report(&throttle, ThrottleSignal::Throttled, 1);
    assert_limits(&throttle, 4, 60.0);
    assert!(snapshot(&throttle, GMAIL).is_slowed_down());
    for _ in 0..12 {
        clock.advance(2 * MINUTE);
        report(&throttle, ThrottleSignal::Throttled, 1);
    }
    assert_limits(&throttle, 1, 6.0);
}

#[test]
fn a_burst_of_signals_halves_only_once_per_cooldown() {
    let (throttle, clock) = throttle(at_full_speed(16, 120.0));
    report(&throttle, ThrottleSignal::Throttled, 20);
    assert_limits(&throttle, 8, 60.0);
    clock.advance(61 * SECOND);
    report(&throttle, ThrottleSignal::Throttled, 1);
    assert_limits(&throttle, 4, 30.0);
}

#[test]
fn successes_raise_the_limits_step_by_step_after_the_cooldown() {
    let (throttle, clock) = throttle(at_full_speed(8, 120.0));
    report(&throttle, ThrottleSignal::Throttled, 1);
    report(&throttle, ThrottleSignal::Success, 10);
    assert_limits(&throttle, 4, 60.0);
    clock.advance(61 * SECOND);
    report(&throttle, ThrottleSignal::Success, 5);
    assert_limits(&throttle, 5, 72.0);
    report(&throttle, ThrottleSignal::Success, 100);
    assert_limits(&throttle, 8, 120.0);
    assert!(!snapshot(&throttle, GMAIL).is_slowed_down());
}

#[test]
fn a_throttle_signal_restarts_the_count_of_successes() {
    let (throttle, clock) = throttle(options(limits(8, 120.0), limits(4, 120.0)));
    report(&throttle, ThrottleSignal::Success, 4);
    report(&throttle, ThrottleSignal::Throttled, 1);
    clock.advance(5 * MINUTE);
    report(&throttle, ThrottleSignal::Success, 1);
    assert_limits(&throttle, 2, 60.0);
}

#[test]
fn only_a_burst_of_failed_connections_slows_down() {
    let (throttle, clock) = throttle(at_full_speed(8, 120.0));
    report(&throttle, ThrottleSignal::ConnectionFailure, 2);
    clock.advance(5 * MINUTE);
    report(&throttle, ThrottleSignal::ConnectionFailure, 2);
    assert_limits(&throttle, 8, 120.0);
    report(&throttle, ThrottleSignal::ConnectionFailure, 1);
    assert_limits(&throttle, 4, 60.0);
}

#[test]
fn a_success_forgets_failed_connections() {
    let (throttle, _) = throttle(at_full_speed(8, 120.0));
    report(&throttle, ThrottleSignal::ConnectionFailure, 2);
    report(&throttle, ThrottleSignal::Success, 1);
    report(&throttle, ThrottleSignal::ConnectionFailure, 1);
    assert_limits(&throttle, 8, 120.0);
}

#[test]
fn a_lease_reports_for_its_destination() {
    let (throttle, _) = throttle(at_full_speed(8, 120.0));
    take(&throttle, "Gmail.com").report(ThrottleSignal::Throttled);
    assert_limits(&throttle, 4, 60.0);
}

#[test]
fn destinations_are_independent_and_their_case_does_not_matter() {
    let (throttle, _) = throttle(at_full_speed(1, 120.0));
    let _lease = take(&throttle, "Gmail.com");
    assert_eq!(denial(&throttle, "gmail.COM").0, ThrottleDenial::ConnectionLimit);
    let _other = take(&throttle, "outlook.com");
}

#[test]
fn a_new_destination_starts_slowly() {
    let (throttle, _) = throttle(ThrottleOptions::default());
    drop(take(&throttle, GMAIL));
    assert_limits(&throttle, 5, 120.0);
    assert_eq!(snapshot(&throttle, GMAIL).ceiling, limits(20, 600.0));
    assert!(throttle.snapshot("never-used.example").is_none());
}

#[test]
fn idle_destinations_are_forgotten_and_used_ones_kept() {
    let (throttle, clock) = throttle(ThrottleOptions::default());
    let held = take(&throttle, "held.example");
    for i in 0..1_000 {
        drop(take(&throttle, &format!("d{i}.example")));
    }
    clock.advance(14 * MINUTE);
    drop(take(&throttle, "fresh.example"));
    assert_eq!(throttle.tracked_destinations(), 1_002);
    clock.advance(2 * MINUTE);
    drop(take(&throttle, "fresh.example"));
    assert_eq!(throttle.tracked_destinations(), 2);
    assert_eq!(snapshot(&throttle, "held.example").connections_in_use, 1);
    drop(held);
}

#[test]
fn the_number_of_tracked_destinations_is_bounded() {
    let (throttle, _) = throttle(ThrottleOptions { max_tracked_destinations: 50, ..ThrottleOptions::default() });
    for i in 0..2_000 {
        drop(take(&throttle, &format!("d{i}.example")));
        assert!(throttle.tracked_destinations() <= 50);
    }
}

#[test]
fn a_destination_in_use_is_never_forgotten() {
    let (throttle, _) = throttle(ThrottleOptions { max_tracked_destinations: 5, ..ThrottleOptions::default() });
    let leases: Vec<ThrottleLease> = (0..20).map(|i| take(&throttle, &format!("d{i}.example"))).collect();
    assert_eq!(throttle.tracked_destinations(), 20);
    drop(leases);
    drop(take(&throttle, "x.example"));
    assert_eq!(throttle.tracked_destinations(), 1);
}

#[test]
fn many_threads_never_exceed_the_connection_limit() {
    let options = ThrottleOptions { burst: 1_000 * SECOND, ..at_full_speed(5, 1_000_000.0) };
    let (throttle, _) = throttle(options);
    let (in_flight, most_seen, acquired) = (AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0));
    on_threads(16, |_| {
        for _ in 0..3_000 {
            let Ok(lease) = throttle.acquire(GMAIL) else { continue };
            most_seen.fetch_max(in_flight.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            acquired.fetch_add(1, Ordering::SeqCst);
            std::hint::spin_loop();
            in_flight.fetch_sub(1, Ordering::SeqCst);
            drop(lease);
        }
    });
    assert!(most_seen.into_inner() <= 5);
    assert!(acquired.into_inner() > 0);
    assert_eq!(snapshot(&throttle, GMAIL).connections_in_use, 0);
}

#[test]
fn many_threads_never_exceed_the_message_allowance() {
    let (throttle, _) = throttle(at_full_speed(10_000, 600.0));
    let granted = AtomicUsize::new(0);
    on_threads(16, |_| {
        let leases = (0..500).filter_map(|_| throttle.acquire(GMAIL).ok()).count();
        granted.fetch_add(leases, Ordering::SeqCst);
    });
    assert_eq!(granted.into_inner(), 100);
}

#[test]
fn forgetting_destinations_under_load_keeps_the_count_of_connections_right() {
    let options = ThrottleOptions {
        burst: 1_000 * SECOND,
        max_tracked_destinations: 8,
        ..at_full_speed(2, 1_000_000.0)
    };
    let (throttle, _) = throttle(options);
    let in_flight: [AtomicU32; 16] = std::array::from_fn(|_| AtomicU32::new(0));
    on_threads(16, |worker| {
        let mut random = Random::new(worker as u64);
        for _ in 0..3_000 {
            let picked = random.below(in_flight.len());
            let Ok(lease) = throttle.acquire(&format!("k{picked}")) else { continue };
            assert!(in_flight[picked].fetch_add(1, Ordering::SeqCst) < 2);
            std::hint::spin_loop();
            in_flight[picked].fetch_sub(1, Ordering::SeqCst);
            drop(lease);
        }
    });
}

#[test]
fn impossible_options_are_refused() {
    let default = ThrottleOptions::default;
    let refused = [
        ThrottleOptions { ceiling: limits(0, 10.0), ..default() },
        ThrottleOptions { ceiling: limits(10, f64::NAN), ..default() },
        ThrottleOptions { decrease_factor: 1.5, ..default() },
        ThrottleOptions { floor: limits(0, 6.0), ..default() },
        ThrottleOptions { initial: limits(5, 1.0), ..default() },
        ThrottleOptions { burst: Duration::ZERO, ..default() },
    ];
    for options in refused {
        assert!(DestinationThrottle::new(clock(), options.clone()).is_err(), "{options:?}");
    }
}
