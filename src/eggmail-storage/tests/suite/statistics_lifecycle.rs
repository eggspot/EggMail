use std::collections::BTreeMap;

use eggmail_storage::instants;
use eggmail_storage::options::RetentionOptions;
use eggmail_storage::records::{DeliveryOutcome, StatCounter, StatKey, StatPeriod};
use eggmail_testkit::accelerated;
use time::{Duration as Span, OffsetDateTime};
use uuid::Uuid;

use crate::harness::{DAY, HOUR, START, TENANT_A, TENANT_B, TestStore};

const SENDING_DOMAIN: &str = "s.example";
const HOURS_OF_A: [i64; 3] = [9, 14, 22];

type Rows = BTreeMap<(OffsetDateTime, Uuid, String), (i64, i64)>;

#[derive(Debug, Clone, Copy)]
struct Scenario {
    hourly_days: u32,
    daily_days: u32,
    days: i64,
    maintain_every: i64,
    domains: i64,
    top: usize,
}

struct Lifecycle {
    store: TestStore,
    scenario: Scenario,
    first_day: i64,
    rolled_up: u64,
    expired: u64,
}

fn hourly_of(day: i64, first_day: i64, domains: i64) -> Rows {
    let start = instants::day_start(day);
    let multiplier = 1 + (day - first_day) % 3;
    let mut rows = Rows::new();
    for hour in HOURS_OF_A {
        for number in 0..domains {
            let weight = domains - number;
            let key = (start + Span::hours(hour), TENANT_A, format!("d{number}"));
            rows.insert(key, (weight * multiplier, weight));
        }
    }

    let noon = start + Span::hours(12);
    rows.insert((noon, TENANT_B, "b0".to_owned()), (5, 4));
    rows.insert((noon, TENANT_B, "b1".to_owned()), (3, 2));
    rows
}

fn daily_of(day: i64, first_day: i64, domains: i64, top: usize) -> Rows {
    let mut by_tenant: BTreeMap<Uuid, BTreeMap<String, (i64, i64)>> = BTreeMap::new();
    for ((_, tenant_id, domain), (accepted, delivered)) in hourly_of(day, first_day, domains) {
        let total = by_tenant.entry(tenant_id).or_default().entry(domain).or_default();
        *total = (total.0 + accepted, total.1 + delivered);
    }

    let start = instants::day_start(day);
    let mut rows = Rows::new();
    for (tenant_id, totals) in by_tenant {
        let mut ranked: Vec<(String, (i64, i64))> = totals.into_iter().collect();
        ranked.sort_by_key(|(domain, (accepted, delivered))| (-(accepted + delivered), domain.clone()));
        for (rank, (domain, (accepted, delivered))) in ranked.into_iter().enumerate() {
            let domain = if rank < top { domain } else { "other".to_owned() };
            let total = rows.entry((start, tenant_id, domain)).or_default();
            *total = (total.0 + accepted, total.1 + delivered);
        }
    }

    rows
}

impl Lifecycle {
    async fn run(store: TestStore, scenario: Scenario) -> Self {
        let store = store
            .reopen_with(|options| {
                options.retention = RetentionOptions {
                    stats_hourly_days: scenario.hourly_days,
                    stats_daily_days: scenario.daily_days,
                    recipient_domain_top_n_daily: scenario.top,
                    metadata_days: 0,
                    webhook_outbox_days: 0,
                    webhook_attempt_log_days: 0,
                    ..RetentionOptions::default()
                };
            })
            .await;
        let first_day = instants::day_number(store.now());
        let mut lifecycle = Self { store, scenario, first_day, rolled_up: 0, expired: 0 };
        let mut runs = 0;
        for day in 0..scenario.days {
            lifecycle.store.clock.set_wall_clock(START + Span::days(day));
            lifecycle.add_today();
            if (day + 1) % scenario.maintain_every != 0 && day != scenario.days - 1 {
                continue;
            }

            lifecycle.maintain_and_check().await;
            runs += 1;
            if runs % 5 == 0 {
                lifecycle.maintain_and_check().await;
            }
        }

        assert!(lifecycle.rolled_up > 0, "{scenario:?} never rolled up a day");
        let is_limited = scenario.hourly_days > 0 || scenario.daily_days > 0;
        assert_eq!(lifecycle.expired > 0, is_limited, "{scenario:?} deleted {} rows", lifecycle.expired);
        lifecycle
    }

    fn add_today(&self) {
        let today = instants::day_number(self.store.now());
        for ((hour_start, tenant_id, domain), (accepted, delivered)) in
            hourly_of(today, self.first_day, self.scenario.domains)
        {
            let key = StatKey {
                hour_start,
                tenant_id,
                sending_domain: SENDING_DOMAIN.to_owned(),
                recipient_domain: domain,
            };
            self.store.statistics.add(key.clone(), StatCounter::Accepted, accepted);
            self.store.statistics.add(key, StatCounter::Delivered, delivered);
        }
    }

    async fn maintain_and_check(&mut self) {
        self.store.flush().await;
        for report in self.store.maintain().await {
            match report.job {
                "stats.rollup" => self.rolled_up += report.rows,
                "stats.retention" => self.expired += report.rows,
                _ => {}
            }
        }

        let Scenario { hourly_days, daily_days, domains, top, .. } = self.scenario;
        let now = self.store.now();
        let today = instants::day_number(now);
        let last_complete_day = instants::day_number(now - HOUR) - 1;
        let is_kept = |day: i64, days: u32| days == 0 || day >= today - i64::from(days);
        let mut hourly = Rows::new();
        let mut daily = Rows::new();
        for day in self.first_day..=today {
            if is_kept(day, hourly_days) {
                hourly.append(&mut hourly_of(day, self.first_day, domains));
            }

            if day <= last_complete_day && is_kept(day, daily_days) {
                daily.append(&mut daily_of(day, self.first_day, domains, top));
            }
        }

        let when = format!("{:?} on {now}", self.scenario);
        assert_same_rows(&hourly, &self.stored(StatPeriod::Hour).await, &when);
        assert_same_rows(&daily, &self.stored(StatPeriod::Day).await, &when);
        assert_eq!(self.store.rows_in("stat_aggregate").await, (hourly.len() + daily.len()) as i64, "{when}");
    }

    async fn stored(&self, period: StatPeriod) -> Rows {
        let from = instants::day_start(self.first_day - 2);
        let until = self.store.now() + 2 * DAY;
        let found = self.store.statistics.query(None, from, until, period).await.expect("readable");
        let mut rows = Rows::new();
        for row in found {
            assert_eq!((row.period, row.sending_domain.as_str()), (period, SENDING_DOMAIN));
            let counts = (row.counts.get(StatCounter::Accepted), row.counts.get(StatCounter::Delivered));
            assert_eq!(row.counts.total(), counts.0 + counts.1);
            let key = (row.period_start, row.tenant_id, row.recipient_domain);
            assert_eq!(rows.insert(key.clone(), counts), None, "{key:?} was returned twice");
        }

        rows
    }

    async fn days_of_b(&self, from_day: i64, until_day: i64) -> Vec<i64> {
        let (from, until) = (instants::day_start(from_day), instants::day_start(until_day));
        let rows = self.store.statistics.query(Some(TENANT_B), from, until, StatPeriod::Day).await.expect("readable");
        let mut days: Vec<i64> = rows.iter().map(|row| instants::day_number(row.period_start)).collect();
        days.sort_unstable();
        days
    }
}

fn assert_same_rows(expected: &Rows, stored: &Rows, when: &str) {
    let missing: Vec<_> = expected.iter().filter(|(key, counts)| stored.get(key) != Some(counts)).take(3).collect();
    let unexpected: Vec<_> = stored.iter().filter(|(key, _)| !expected.contains_key(key)).take(3).collect();
    assert!(missing.is_empty() && unexpected.is_empty(), "{when}: missing {missing:?}, unexpected {unexpected:?}");
}

fn scaled_days(days: usize) -> i64 {
    i64::try_from(accelerated::scaled(days)).expect("a number of days")
}

on_full_stores! {
    async fn days_roll_up_to_their_top_domains_and_expire_with_history(store) {
        let days = scaled_days(20);
        let scenario = Scenario { hourly_days: 4, daily_days: 12, days, maintain_every: 1, domains: 8, top: 3 };
        Lifecycle::run(store, scenario).await;
    }
}

on_stores_without_history! {
    async fn days_roll_up_to_their_top_domains_and_expire(store) {
        let days = scaled_days(55);
        let scenario = Scenario { hourly_days: 10, daily_days: 40, days, maintain_every: 1, domains: 8, top: 3 };
        Lifecycle::run(store, scenario).await;
    }

    async fn statistics_without_a_limit_are_kept_forever(store) {
        let days = scaled_days(45);
        let scenario = Scenario { hourly_days: 0, daily_days: 0, days, maintain_every: 3, domains: 6, top: 2 };
        Lifecycle::run(store, scenario).await;
    }

    async fn a_maintenance_gap_longer_than_the_hourly_retention_loses_no_day(store) {
        let scenario =
            Scenario { hourly_days: 10, daily_days: 40, days: 60, maintain_every: 60, domains: 5, top: 3 };
        Lifecycle::run(store, scenario).await;
    }

    async fn the_default_retention_keeps_30_days_of_hours_and_400_days(store) {
        let defaults = RetentionOptions::default();
        assert_eq!((defaults.stats_hourly_days, defaults.stats_daily_days), (30, 400));
        let scenario =
            Scenario { hourly_days: 30, daily_days: 400, days: 450, maintain_every: 20, domains: 3, top: 10 };
        let mut lifecycle = Lifecycle::run(store, scenario).await;
        let today = instants::day_number(lifecycle.store.now());
        let oldest = [today - 400, today - 400, today - 399, today - 399];
        assert_eq!(lifecycle.days_of_b(today - 401, today - 398).await, oldest);

        lifecycle.store.clock.advance(DAY);
        lifecycle.add_today();
        lifecycle.maintain_and_check().await;
        assert_eq!(lifecycle.days_of_b(today - 401, today - 398).await, oldest[2..]);
    }
}

on_every_store! {
    async fn recent_events_stay_at_their_limit_while_deliveries_continue(store) {
        let store = store.reopen_with(|options| options.history.recent_events = 12).await;
        for day in 0..6 {
            for number in 0..5 {
                store.accept_to(&[format!("u{day}-{number}@example.org").as_str()]).await;
            }

            for delivery in store.claim().await {
                store.record(&delivery, DeliveryOutcome::Delivered).await;
            }

            store.maintain().await;
            let events = store.recent_events(None, 1000).await;
            assert!(events.len() <= 12, "day {day}: {}", events.len());
            assert!(events.is_sorted_by(|newer, older| newer.at >= older.at));
            assert!(store.rows_in("recent_event").await <= 12, "day {day}");
            store.clock.advance(DAY);
        }

        assert_eq!(store.recent_events(None, 1000).await.len(), 12);
    }
}
