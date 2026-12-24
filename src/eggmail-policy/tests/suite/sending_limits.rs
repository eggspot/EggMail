use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use eggmail_core::Clock as _;
use eggmail_policy::sending_limits::SendingUsage;
use eggmail_policy::{LimitSet, SendingDecision, SendingLimits, SendingLimitsOptions, warm_up};
use eggmail_storage::records::{CounterScope, CounterWindow};
use eggmail_testkit::ManualClock;
use time::macros::{date, datetime};
use uuid::Uuid;

use crate::support::{DAY, HOUR, NOW, OTHER_TENANT, SECOND, TENANT, clock, on_threads};

const UNLIMITED: LimitSet = LimitSet { per_hour: None, per_day: None };

fn per_hour(limit: i64) -> LimitSet {
    LimitSet { per_hour: Some(limit), per_day: None }
}

fn per_day(limit: i64) -> LimitSet {
    LimitSet { per_hour: None, per_day: Some(limit) }
}

fn limits(options: SendingLimitsOptions) -> (Arc<SendingLimits>, Arc<ManualClock>) {
    let clock = clock();
    (SendingLimits::new(clock.clone(), options), clock)
}

fn tenant_limits(tenant: LimitSet) -> SendingLimitsOptions {
    SendingLimitsOptions { tenant, ..Default::default() }
}

fn allowed(limits: &SendingLimits, tenant_id: Uuid, domain: Option<&str>, attempts: usize) -> usize {
    (0..attempts).filter(|_| limits.reserve(tenant_id, domain, 1).is_allowed()).count()
}

fn usage(limits: &SendingLimits, tenant_id: Uuid, scope: CounterScope, window: CounterWindow) -> SendingUsage {
    let usage = limits.usage(tenant_id, Some("a.example"));
    usage.into_iter().find(|usage| usage.scope == scope && usage.window == window).expect("counted")
}

#[test]
fn nothing_is_limited_by_default_but_everything_is_counted() {
    let (limits, _) = limits(SendingLimitsOptions::default());
    assert_eq!(allowed(&limits, TENANT, Some("example.com"), 1_000), 1_000);
    let usage = limits.usage(TENANT, Some("example.com"));
    assert_eq!(usage.len(), 6);
    assert!(usage.iter().all(|usage| usage.used == 1_000 && usage.limit.is_none()));
}

#[test]
fn an_hourly_limit_holds_mail_until_the_next_hour() {
    let (limits, clock) = limits(tenant_limits(per_hour(3)));
    assert_eq!(allowed(&limits, TENANT, None, 3), 3);
    let SendingDecision::Deferred { until, limit } = limits.reserve(TENANT, None, 1) else {
        panic!("the limit is reached");
    };
    assert_eq!(until, datetime!(2026-10-12 09:00 UTC));
    assert_eq!((limit.scope, limit.window), (CounterScope::Tenant, CounterWindow::Hour));
    assert_eq!(limit.reason, "tenant hourly limit reached");
    clock.set_wall_clock(until);
    assert!(limits.reserve(TENANT, None, 1).is_allowed());
}

#[test]
fn a_daily_limit_holds_mail_until_midnight_utc() {
    let (limits, clock) = limits(SendingLimitsOptions { global: per_day(2), ..Default::default() });
    assert!(limits.reserve(TENANT, None, 1).is_allowed());
    assert!(limits.reserve(OTHER_TENANT, None, 1).is_allowed());
    let midnight = datetime!(2026-10-13 00:00 UTC);
    clock.set_wall_clock(midnight - SECOND);
    let SendingDecision::Deferred { until, limit } = limits.reserve(TENANT, None, 1) else {
        panic!("the limit is reached");
    };
    assert_eq!((until, limit.scope), (midnight, CounterScope::Global));
    clock.advance(SECOND);
    assert!(limits.reserve(TENANT, None, 1).is_allowed());
}

#[test]
fn a_tenant_can_have_its_own_limits() {
    let (limits, _) = limits(tenant_limits(per_day(2)));
    limits.set_tenant_limits(OTHER_TENANT, per_day(5));
    assert_eq!(allowed(&limits, TENANT, None, 10), 2);
    assert_eq!(allowed(&limits, OTHER_TENANT, None, 10), 5);
    limits.clear_tenant_limits(OTHER_TENANT);
    assert_eq!(allowed(&limits, OTHER_TENANT, None, 1), 0);
}

#[test]
fn a_refused_message_is_counted_nowhere() {
    let (limits, _) = limits(SendingLimitsOptions { global: per_day(1), ..Default::default() });
    assert!(limits.reserve(TENANT, Some("a.example"), 1).is_allowed());
    assert!(!limits.reserve(OTHER_TENANT, Some("b.example"), 1).is_allowed());
    for usage in limits.usage(OTHER_TENANT, Some("b.example")) {
        assert_eq!(usage.used, i64::from(usage.scope == CounterScope::Global), "{usage:?}");
    }
}

#[test]
fn every_sending_domain_has_its_own_count() {
    let (limits, _) = limits(SendingLimitsOptions { sending_domain: per_hour(2), ..Default::default() });
    assert!(limits.reserve(TENANT, Some("a.example"), 1).is_allowed());
    assert!(limits.reserve(TENANT, Some("A.example."), 1).is_allowed());
    let SendingDecision::Deferred { limit, .. } = limits.reserve(TENANT, Some("a.example"), 1) else {
        panic!("the limit is reached");
    };
    assert_eq!(limit.scope, CounterScope::SendingDomain);
    assert!(limits.reserve(TENANT, Some("b.example"), 1).is_allowed());
}

#[test]
fn the_warm_up_grows_every_day_and_ends_after_eleven() {
    let first_day = date!(2026 - 10 - 12);
    let expected = [50, 100, 200, 400, 800, 1_500, 3_000, 5_000, 10_000, 20_000, 40_000].map(Some);
    let days = std::iter::successors(Some(first_day), |day| day.next_day());
    let caps = days.map(|day| warm_up::daily_cap(first_day, day));
    assert!(caps.take(13).eq(expected.into_iter().chain([None, None])));
    assert_eq!(warm_up::daily_cap(first_day, date!(2026 - 10 - 01)), Some(50));
}

#[test]
fn a_new_domain_may_send_more_every_day() {
    let (limits, clock) = limits(SendingLimitsOptions::default());
    limits.start_warm_up("New.example", date!(2026 - 10 - 12));
    assert_eq!(allowed(&limits, TENANT, Some("new.example"), 60), 50);
    let SendingDecision::Deferred { until, limit } = limits.reserve(TENANT, Some("new.example"), 1) else {
        panic!("the cap is reached");
    };
    assert_eq!((limit.scope, limit.window), (CounterScope::SendingDomain, CounterWindow::Day));
    assert_eq!(until, datetime!(2026-10-13 00:00 UTC));
    assert_eq!(allowed(&limits, TENANT, Some("old.example"), 500), 500);
    clock.set_wall_clock(until);
    assert_eq!(allowed(&limits, TENANT, Some("new.example"), 120), 100);
    clock.set_wall_clock(NOW + 11 * DAY);
    assert!(limits.reserve(TENANT, Some("new.example"), 100_000).is_allowed());
}

#[test]
fn the_stricter_of_the_warm_up_and_the_domain_limit_wins() {
    let is_warm_up_limit = |limit| {
        let (limits, _) = limits(SendingLimitsOptions { sending_domain: limit, ..Default::default() });
        limits.start_warm_up("a.example", date!(2026 - 10 - 12));
        let daily = usage(&limits, TENANT, CounterScope::SendingDomain, CounterWindow::Day);
        limits.stop_warm_up("a.example");
        let after_warm_up = usage(&limits, TENANT, CounterScope::SendingDomain, CounterWindow::Day);
        assert_eq!((after_warm_up.limit, after_warm_up.is_warm_up_limit), (limit.per_day, false));
        (daily.limit, daily.is_warm_up_limit)
    };
    assert_eq!(is_warm_up_limit(per_day(5)), (Some(5), false));
    assert_eq!(is_warm_up_limit(per_day(500)), (Some(50), true));
    assert_eq!(is_warm_up_limit(UNLIMITED), (Some(50), true));
}

#[test]
fn a_request_that_can_never_fit_is_refused_instead_of_held() {
    let (limits_of_zero, _) = limits(tenant_limits(LimitSet { per_hour: Some(10), per_day: Some(0) }));
    let SendingDecision::Rejected { limit } = limits_of_zero.reserve(TENANT, None, 1) else {
        panic!("a limit of zero never allows anything");
    };
    assert_eq!(limit.reason, "tenant limit is zero or smaller than the request");

    let (limits_of_ten, _) = limits(SendingLimitsOptions { global: per_hour(10), ..Default::default() });
    assert!(matches!(limits_of_ten.reserve(TENANT, None, 11), SendingDecision::Rejected { .. }));
    assert!(limits_of_ten.reserve(TENANT, None, 10).is_allowed());
}

#[test]
fn a_batch_too_big_for_todays_warm_up_waits_for_a_later_day() {
    let (limits, _) = limits(SendingLimitsOptions::default());
    limits.start_warm_up("new.example", date!(2026 - 10 - 12));
    assert!(matches!(limits.reserve(TENANT, Some("new.example"), 60), SendingDecision::Deferred { .. }));
}

#[test]
fn a_released_reservation_makes_room_and_never_counts_below_zero() {
    let (limits, _) = limits(tenant_limits(per_hour(2)));
    assert_eq!(allowed(&limits, TENANT, Some("a.example"), 3), 2);
    limits.release(TENANT, Some("a.example"), 1, NOW);
    assert!(limits.reserve(TENANT, Some("a.example"), 1).is_allowed());
    limits.release(TENANT, Some("a.example"), 10, NOW);
    assert!(limits.usage(TENANT, Some("a.example")).iter().all(|usage| usage.used == 0));
}

#[test]
fn a_release_goes_to_the_hour_of_its_reservation() {
    let (limits, clock) = limits(tenant_limits(per_hour(2)));
    let SendingDecision::Allowed { reserved_at } = limits.reserve(TENANT, None, 1) else {
        panic!("nothing was sent yet");
    };
    clock.advance(HOUR);
    assert!(limits.reserve(TENANT, None, 1).is_allowed());
    limits.release(TENANT, None, 1, reserved_at);
    assert_eq!(usage(&limits, TENANT, CounterScope::Tenant, CounterWindow::Hour).used, 1);
    assert_eq!(usage(&limits, TENANT, CounterScope::Tenant, CounterWindow::Day).used, 1);
}

#[test]
fn counts_of_past_windows_are_forgotten() {
    let (limits, clock) = limits(SendingLimitsOptions::default());
    limits.reserve(TENANT, Some("a.example"), 1);
    assert_eq!(limits.tracked_counters(), 6);
    clock.advance(3 * DAY);
    limits.reserve(TENANT, Some("a.example"), 1);
    assert_eq!(limits.tracked_counters(), 6);
    assert!(clock.now() > NOW);
}

#[test]
fn many_threads_use_a_limit_up_exactly() {
    let (limits, _) = limits(tenant_limits(per_day(1_000)));
    let reserved = AtomicI64::new(0);
    on_threads(32, |_| {
        let count = allowed(&limits, TENANT, Some("a.example"), 100);
        reserved.fetch_add(i64::try_from(count).expect("small"), Ordering::SeqCst);
    });
    assert_eq!(reserved.into_inner(), 1_000);
    assert_eq!(usage(&limits, TENANT, CounterScope::Tenant, CounterWindow::Day).used, 1_000);
}

#[test]
fn many_threads_respect_the_global_and_the_tenant_limits_together() {
    let (limits, _) = limits(SendingLimitsOptions { global: per_day(500), tenant: per_day(200), ..Default::default() });
    let tenants = [Uuid::new_v4(), Uuid::new_v4(), Uuid::new_v4()];
    let reserved = [const { AtomicI64::new(0) }; 3];
    on_threads(24, |worker| {
        let count = allowed(&limits, tenants[worker % 3], None, 100);
        reserved[worker % 3].fetch_add(i64::try_from(count).expect("small"), Ordering::SeqCst);
    });
    let reserved = reserved.map(AtomicI64::into_inner);
    assert_eq!(reserved.iter().sum::<i64>(), 500);
    for (tenant, reserved) in tenants.into_iter().zip(reserved) {
        assert!(reserved <= 200);
        assert_eq!(usage(&limits, tenant, CounterScope::Tenant, CounterWindow::Day).used, reserved);
    }
}
