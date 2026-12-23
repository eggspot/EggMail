use std::collections::HashMap;
use std::ops::Range;
use std::time::Duration;

use eggmail_policy::SendingDecision;
use eggmail_storage::records::{CounterScope, CounterWindow, MessageEventType, StatCounter};
use eggmail_testkit::{Random, accelerated};
use time::OffsetDateTime;
use time::macros::datetime;

use crate::runtime_rig::{Internet, RECIPIENT, ServerRig, World};
use crate::stores::{DAY, HOUR, MINUTE, only};

const TENANT_LIMITS: [(&str, &str); 2] = [("Sending:TenantPerHour", "3"), ("Sending:TenantPerDay", "5")];
const WARM_UP: [usize; 5] = [50, 100, 200, 400, 800];
const HALF_HOURS_IN_A_WEEK: usize = 7 * 24 * 2;
const DOWNTIME_MINUTES: Range<usize> = 1..90;

impl ServerRig {
    fn reserve(&self, sending_domain: Option<&str>) -> SendingDecision {
        self.runtime.outbound.limits.reserve(self.acme.id, sending_domain, 1)
    }

    fn used(&self, window: CounterWindow) -> i64 {
        let usage = self.runtime.outbound.limits.usage(self.acme.id, None);
        let of_tenant = usage.iter().find(|usage| (usage.scope, usage.window) == (CounterScope::Tenant, window));
        of_tenant.expect("the usage of the tenant").used
    }
}

on_both_stores! {
    async fn a_restart_does_not_reset_the_sending_counters(store) {
        let rig = World::new(store).await.with_settings(&TENANT_LIMITS).start().await;
        for _ in 0..3 {
            assert!(rig.reserve(None).is_allowed());
        }

        assert!(matches!(rig.reserve(None), SendingDecision::Deferred { .. }));
        let rig = rig.restart().await;
        assert_eq!((rig.used(CounterWindow::Hour), rig.used(CounterWindow::Day)), (3, 3));
        let SendingDecision::Deferred { limit, .. } = rig.reserve(None) else {
            panic!("the tenant is over its limit");
        };
        assert_eq!(limit.reason, "tenant hourly limit reached");
    }

    async fn a_crash_loses_only_what_was_counted_since_the_last_save(store) {
        let rig = World::new(store).await.with_settings(&TENANT_LIMITS).start().await;
        rig.reserve(None);
        rig.reserve(None);
        rig.runtime.outbound.save_sending_counters().await;
        rig.reserve(None);
        let rig = rig.crash().await.start().await;
        assert_eq!(rig.used(CounterWindow::Hour), 2);
    }

    async fn mail_waiting_at_a_restart_is_delivered_afterwards(store) {
        let rig = ServerRig::start(store).await;
        rig.internet.disconnect();
        let id = rig.submit("waiting", &[RECIPIENT]).await;
        rig.settle().await;
        let rig = rig.restart().await;
        rig.internet.reconnect();
        rig.run_until_quiet().await;
        assert_eq!(rig.final_state_of(id).await, Some(MessageEventType::Delivered));
        assert_eq!(rig.internet.remote.only_message().recipients, [RECIPIENT]);
        assert_eq!(rig.count_of(StatCounter::Accepted).await, 1);
    }

    async fn sessions_counted_before_a_restart_are_in_the_tls_report(store) {
        let internet = Internet::offering_start_tls().await;
        internet.dns.txt("_smtp._tls.dest.example", "v=TLSRPTv1; rua=mailto:tlsrpt@dest1.example");
        internet.publish_the_certificate();
        let rig = World::around(store, internet).await.start().await;
        rig.accept("encrypted", &[RECIPIENT]).await;
        rig.run_until_quiet().await;
        assert!(rig.internet.remote.only_message().is_encrypted);

        let rig = rig.restart().await;
        let buckets = rig.config.tls_report_buckets(i64::MAX, 10).await.expect("the counters are readable");
        assert_eq!(only(buckets).policy_domain, "dest.example");
        rig.pass(DAY);
        let reporting = rig.runtime.outbound.tls_reporting.as_ref().expect("reports are on");
        assert_eq!(reporting.sender.run_once().await.expect("the reports are sent"), 1);
        rig.run_until_quiet().await;
        assert_eq!(rig.internet.remote.messages_to("tlsrpt@dest1.example").len(), 1);
    }

    async fn the_sending_counters_follow_a_model_through_a_week_of_saves_crashes_and_restarts(store) {
        store.clock.set_wall_clock(datetime!(2026-12-28 12:30 UTC));
        let seed = accelerated::seed(20_261_228);
        let mut random = Random::new(seed);
        let limits = [("Sending:TenantPerHour", "6"), ("Sending:TenantPerDay", "40")];
        let mut rig = World::new(store).await.with_settings(&limits).start().await;
        let (mut live, mut saved) = (Counters::default(), Counters::default());
        let mut walk = Walk::default();
        for step in 0..accelerated::scaled(HALF_HOURS_IN_A_WEEK) {
            rig.pass(30 * MINUTE);
            for _ in 0..random.below(5) {
                let now = rig.now();
                let is_expected = live.allow_another(now);
                let decision = rig.reserve(None);
                assert_eq!(decision.is_allowed(), is_expected, "step {step} of seed {seed}: {decision:?}");
                match decision {
                    SendingDecision::Deferred { limit, .. } if limit.window == CounterWindow::Hour => {
                        walk.refused_by_the_hour += 1;
                    }
                    SendingDecision::Deferred { until, .. } => {
                        walk.refused_by_the_day += 1;
                        assert_eq!(until, now.replace_time(time::Time::MIDNIGHT) + DAY);
                    }
                    _ => live.count(now),
                }
            }

            if random.below(10) < 3 {
                rig.runtime.outbound.save_state().await;
                saved = live.clone();
            }

            if random.below(100) < 7 {
                let world = if random.chance(2) {
                    walk.crashes += 1;
                    live = saved.clone();
                    rig.crash().await
                } else {
                    walk.restarts += 1;
                    saved = live.clone();
                    rig.stop().await
                };
                if random.chance(2) {
                    world.pass(MINUTE * u32::try_from(random.in_range(DOWNTIME_MINUTES)).expect("small"));
                }

                rig = world.start().await;
                let expected = (live.in_hour(rig.now()), live.in_day(rig.now()));
                assert_eq!((rig.used(CounterWindow::Hour), rig.used(CounterWindow::Day)), expected, "seed {seed}");
            }
        }

        walk.was_eventful(seed);
        rig.runtime.outbound.save_state().await;
        let rows = rig.config.sending_counters(0, 0).await.expect("the counters are readable");
        assert!(rows.len() <= 12, "{} stored counters after the walk of seed {seed}", rows.len());
    }

    async fn the_warm_up_ramp_holds_through_three_starts_a_day(store) {
        let first_day = datetime!(2026-10-12 03:00 UTC);
        let world = World::new(store).await.with_settings(&[("Sending:WarmupEnabled", "true")]);
        let mut rig = world.start().await;
        for (day, limit) in WARM_UP.into_iter().enumerate() {
            let morning = first_day + DAY * u32::try_from(day).expect("a small number");
            rig.clock.set_wall_clock(morning);
            let ends_in_crashes = day % 2 == 1;
            let (mut allowed, mut forgotten) = (0, 0);
            for part in 0..3 {
                rig.runtime.sending_limits.run_once().await;
                let is_last = part == 2;
                let wanted = if is_last { usize::MAX } else { limit / 3 };
                let is_crash = ends_in_crashes && !is_last;
                let mut sent = 0;
                while sent < wanted && rig.reserve(Some("example.org")).is_allowed() {
                    sent += 1;
                    if is_crash && sent == wanted - 2 {
                        rig.runtime.outbound.save_sending_counters().await;
                    }
                }

                allowed += sent;
                rig = if is_crash {
                    forgotten += 2;
                    rig.crash().await.start().await
                } else {
                    rig.restart().await
                };
            }

            assert!((limit..=limit + forgotten).contains(&allowed), "{allowed} on day {day}, not {limit}");
        }
    }
}

#[derive(Debug, Clone, Default)]
struct Counters {
    hours: HashMap<i64, i64>,
    days: HashMap<i64, i64>,
}

impl Counters {
    fn in_hour(&self, now: OffsetDateTime) -> i64 {
        self.hours.get(&window_of(now, HOUR)).copied().unwrap_or_default()
    }

    fn in_day(&self, now: OffsetDateTime) -> i64 {
        self.days.get(&window_of(now, DAY)).copied().unwrap_or_default()
    }

    fn allow_another(&self, now: OffsetDateTime) -> bool {
        self.in_hour(now) < 6 && self.in_day(now) < 40
    }

    fn count(&mut self, now: OffsetDateTime) {
        *self.hours.entry(window_of(now, HOUR)).or_default() += 1;
        *self.days.entry(window_of(now, DAY)).or_default() += 1;
    }
}

fn window_of(now: OffsetDateTime, length: Duration) -> i64 {
    now.unix_timestamp() / i64::try_from(length.as_secs()).expect("a short window")
}

#[derive(Debug, Default)]
struct Walk {
    refused_by_the_hour: usize,
    refused_by_the_day: usize,
    restarts: usize,
    crashes: usize,
}

impl Walk {
    fn was_eventful(&self, seed: u64) {
        let Self { refused_by_the_hour, refused_by_the_day, restarts, crashes } = self;
        let events = [refused_by_the_hour, refused_by_the_day, restarts, crashes];
        assert!(events.into_iter().all(|count| *count > 0), "the walk of seed {seed} was too tame: {self:?}");
    }
}
