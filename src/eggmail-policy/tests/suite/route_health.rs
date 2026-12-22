use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use eggmail_core::Clock as _;
use eggmail_policy::route_health::CircuitState;
use eggmail_policy::{Admission, HealthKey, RouteHealth, RouteHealthOptions};
use eggmail_testkit::ManualClock;

use crate::support::{HOUR, MINUTE, SECOND, clock, on_threads};

fn direct() -> HealthKey {
    HealthKey::route("direct")
}

fn health(failures_until_open: u32) -> (Arc<RouteHealth>, Arc<ManualClock>) {
    let clock = clock();
    let options = RouteHealthOptions {
        failures_until_open,
        max_cooldown: 30 * MINUTE,
        probe_timeout: MINUTE,
        ..RouteHealthOptions::default()
    };
    (RouteHealth::new(clock.clone(), options).expect("valid options"), clock)
}

fn fail(health: &RouteHealth, key: &HealthKey, times: usize) {
    for _ in 0..times {
        health.report_failure(key);
    }
}

#[test]
fn an_unknown_target_is_allowed() {
    let (health, _) = health(3);
    assert_eq!(health.admit(&direct()), Admission::Allowed);
    assert_eq!(health.state(&direct()), CircuitState::Closed);
}

#[test]
fn enough_failures_in_a_row_open_the_circuit() {
    let (health, clock) = health(3);
    fail(&health, &direct(), 2);
    assert_eq!(health.admit(&direct()), Admission::Allowed);
    fail(&health, &direct(), 1);
    let retry_at = clock.now() + 5 * MINUTE;
    assert_eq!(health.admit(&direct()), Admission::Rejected { retry_at });
    assert_eq!(health.state(&direct()), CircuitState::Open { retry_at });
}

#[test]
fn a_success_restarts_the_count_of_failures() {
    let (health, _) = health(3);
    fail(&health, &direct(), 2);
    health.report_success(&direct());
    fail(&health, &direct(), 2);
    assert_eq!(health.admit(&direct()), Admission::Allowed);
}

#[test]
fn old_failures_do_not_add_up() {
    let (health, clock) = health(3);
    fail(&health, &direct(), 2);
    clock.advance(11 * MINUTE);
    fail(&health, &direct(), 1);
    assert_eq!(health.admit(&direct()), Admission::Allowed);
    fail(&health, &direct(), 2);
    assert!(health.admit(&direct()).is_rejected());
}

#[test]
fn after_the_cooldown_exactly_one_probe_is_admitted() {
    let (health, clock) = health(1);
    fail(&health, &direct(), 1);
    clock.advance(4 * MINUTE);
    assert!(health.admit(&direct()).is_rejected());
    clock.advance(MINUTE);
    assert_eq!(health.state(&direct()), CircuitState::HalfOpen);
    assert_eq!(health.admit(&direct()), Admission::Probe);
    assert_eq!(health.admit(&direct()), Admission::Rejected { retry_at: clock.now() + MINUTE });
}

#[test]
fn a_successful_probe_closes_the_circuit() {
    let (health, clock) = health(1);
    fail(&health, &direct(), 1);
    clock.advance(5 * MINUTE);
    assert_eq!(health.admit(&direct()), Admission::Probe);
    health.report_success(&direct());
    assert_eq!(health.admit(&direct()), Admission::Allowed);
    assert_eq!(health.state(&direct()), CircuitState::Closed);
}

#[test]
fn every_failed_probe_doubles_the_cooldown_up_to_the_maximum() {
    let (health, clock) = health(1);
    fail(&health, &direct(), 1);
    let mut cooldown = 5 * MINUTE;
    for next in [10 * MINUTE, 20 * MINUTE, 30 * MINUTE, 30 * MINUTE] {
        clock.advance(cooldown);
        assert_eq!(health.admit(&direct()), Admission::Probe);
        fail(&health, &direct(), 1);
        assert_eq!(health.admit(&direct()), Admission::Rejected { retry_at: clock.now() + next });
        cooldown = next;
    }
}

#[test]
fn a_probe_that_never_reports_back_is_replaced() {
    let (health, clock) = health(1);
    fail(&health, &direct(), 1);
    clock.advance(5 * MINUTE);
    assert_eq!(health.admit(&direct()), Admission::Probe);
    clock.advance(61 * SECOND);
    assert_eq!(health.admit(&direct()), Admission::Probe);
}

#[test]
fn asking_for_availability_never_uses_up_the_probe() {
    let (health, clock) = health(1);
    fail(&health, &direct(), 1);
    assert_eq!(health.unavailable_until(&direct()), Some(clock.now() + 5 * MINUTE));
    clock.advance(5 * MINUTE);
    assert_eq!(health.unavailable_until(&direct()), None);
    assert_eq!(health.unavailable_until(&direct()), None);
    assert_eq!(health.admit(&direct()), Admission::Probe);
    assert_eq!(health.unavailable_until(&direct()), Some(clock.now() + MINUTE));
}

#[test]
fn routes_and_mx_hosts_have_their_own_circuits() {
    let (health, _) = health(1);
    fail(&health, &HealthKey::mx_host("mx1.example.com"), 1);
    assert!(health.admit(&HealthKey::mx_host("MX1.example.com")).is_rejected());
    assert_eq!(health.admit(&HealthKey::mx_host("mx2.example.com")), Admission::Allowed);
    assert_eq!(health.admit(&HealthKey::route("mx1.example.com")), Admission::Allowed);
}

#[test]
fn idle_targets_are_forgotten_and_open_circuits_kept() {
    let (health, clock) = health(2);
    fail(&health, &HealthKey::mx_host("flaky.example"), 1);
    fail(&health, &HealthKey::mx_host("dead.example"), 2);
    clock.advance(2 * HOUR);
    for i in 0..256 {
        health.report_success(&HealthKey::mx_host(&format!("mx{i}.example")));
    }
    assert_eq!(health.tracked_targets(), 1);
    assert_eq!(health.admit(&HealthKey::mx_host("dead.example")), Admission::Probe);
}

#[test]
fn many_threads_get_exactly_one_probe() {
    let (health, clock) = health(1);
    fail(&health, &direct(), 1);
    clock.advance(5 * MINUTE);
    let probes = AtomicU32::new(0);
    on_threads(32, |_| match health.admit(&direct()) {
        Admission::Probe => {
            probes.fetch_add(1, Ordering::SeqCst);
        }
        Admission::Rejected { .. } => {}
        Admission::Allowed => panic!("a half-open circuit admits only a probe"),
    });
    assert_eq!(probes.into_inner(), 1);
}

#[test]
fn failures_on_many_threads_open_the_circuit() {
    let (health, clock) = health(5);
    on_threads(16, |_| fail(&health, &direct(), 12));
    assert_eq!(health.state(&direct()), CircuitState::Open { retry_at: clock.now() + 5 * MINUTE });
}

#[test]
fn impossible_options_are_refused() {
    let default = RouteHealthOptions::default;
    let refused = [
        RouteHealthOptions { failures_until_open: 0, ..default() },
        RouteHealthOptions { cooldown_multiplier: 0.5, ..default() },
        RouteHealthOptions { cooldown: 2 * HOUR, ..default() },
        RouteHealthOptions { probe_timeout: std::time::Duration::ZERO, ..default() },
    ];
    for options in refused {
        assert!(RouteHealth::new(clock(), options.clone()).is_err(), "{options:?}");
    }
}
