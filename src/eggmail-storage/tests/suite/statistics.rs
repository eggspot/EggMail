use std::sync::atomic::{AtomicBool, Ordering};

use eggmail_storage::StorageErrorKind;
use eggmail_storage::options::{RetentionOptions, StorageOptions};
use eggmail_storage::records::{
    AcceptedMessage, DeliveryOutcome, STAT_COUNTERS, StatCounter, StatCounts, StatKey, StatPeriod, StatRow,
};
use time::macros::datetime;
use time::{Duration as Span, OffsetDateTime};
use uuid::Uuid;

use crate::harness::{DAY, HOUR, TENANT_A, TENANT_B, TestStore, only};

const OCTOBER: OffsetDateTime = datetime!(2026-10-01 00:00 UTC);

fn hour(day: i64, hour: i64) -> OffsetDateTime {
    OCTOBER + Span::days(day - 1) + Span::hours(hour)
}

fn series(at: OffsetDateTime, tenant_id: Uuid, sending_domain: &str, recipient_domain: &str) -> StatKey {
    StatKey {
        hour_start: at,
        tenant_id,
        sending_domain: sending_domain.to_owned(),
        recipient_domain: recipient_domain.to_owned(),
    }
}

fn add(store: &TestStore, at: OffsetDateTime, recipient_domain: &str, counter: StatCounter, count: i64) {
    store.statistics.add(series(at, TENANT_A, "s.example", recipient_domain), counter, count);
}

async fn rows(store: &TestStore, from: OffsetDateTime, to: OffsetDateTime, period: StatPeriod) -> Vec<StatRow> {
    store.statistics.query(None, from, to, period).await.expect("the statistics are readable")
}

async fn hourly_of_day(store: &TestStore, day: i64) -> Vec<StatRow> {
    rows(store, hour(day, 0), hour(day + 1, 0), StatPeriod::Hour).await
}

async fn daily_of_day(store: &TestStore, day: i64) -> Vec<StatRow> {
    rows(store, hour(day, 0), hour(day + 1, 0), StatPeriod::Day).await
}

fn accepted(rows: &[StatRow]) -> Vec<(&str, i64)> {
    let mut accepted: Vec<(&str, i64)> =
        rows.iter().map(|row| (row.recipient_domain.as_str(), row.counts.get(StatCounter::Accepted))).collect();
    accepted.sort_unstable();
    accepted
}

async fn with_retention(store: TestStore, retention: RetentionOptions) -> TestStore {
    store.reopen_with(|options| options.retention = retention).await
}

async fn seed_two_complete_days_and_today(store: &TestStore) {
    for day in [9, 10] {
        for (at, domain, counter, count) in [
            (8, "a.example", StatCounter::Accepted, 10),
            (9, "a.example", StatCounter::Accepted, 5),
            (9, "a.example", StatCounter::Delivered, 4),
            (8, "b.example", StatCounter::Accepted, 7),
            (8, "c.example", StatCounter::Accepted, 3),
            (9, "d.example", StatCounter::Accepted, 1),
        ] {
            add(store, hour(day, at), domain, counter, count);
        }
    }

    add(store, hour(12, 8), "a.example", StatCounter::Accepted, 99);
    store.flush().await;
}

on_every_store! {
    async fn counters_are_queried_by_hour_range_and_tenant(store) {
        let counts: [i64; STAT_COUNTERS] = [5, 3, 2, 1, 7, 8, 9, 4, 6];
        for (counter, count) in StatCounter::ALL.iter().zip(counts) {
            add(&store, hour(12, 9), "a.example", *counter, count);
        }

        store.statistics.add(series(hour(12, 10), TENANT_A, "s.example", "a.example"), StatCounter::Accepted, 7);
        store.statistics.add(series(hour(12, 10), TENANT_B, "s.example", "a.example"), StatCounter::Accepted, 8);
        store.flush().await;
        assert_eq!(hourly_of_day(&store, 12).await.len(), 3);
        let expected = StatRow {
            period_start: hour(12, 9),
            period: StatPeriod::Hour,
            tenant_id: TENANT_A,
            sending_domain: "s.example".to_owned(),
            recipient_domain: "a.example".to_owned(),
            counts: StatCounts::new(counts),
        };
        assert_eq!(rows(&store, hour(12, 9), hour(12, 10), StatPeriod::Hour).await, [expected]);
        for (tenant_id, count) in [(TENANT_A, 7), (TENANT_B, 8)] {
            let found = store.statistics.query(Some(tenant_id), hour(12, 10), hour(12, 11), StatPeriod::Hour).await;
            let row = only(found.expect("the statistics are readable"));
            assert_eq!(row.counts, StatCounts::of(StatCounter::Accepted, count));
        }

        assert!(rows(&store, hour(12, 11), hour(12, 12), StatPeriod::Hour).await.is_empty());
        assert!(daily_of_day(&store, 12).await.is_empty());
    }

    async fn counters_add_up_across_flushes_and_inside_an_hour(store) {
        add(&store, hour(12, 9), "a.example", StatCounter::Delivered, 2);
        store.flush().await;
        add(&store, hour(12, 9) + Span::minutes(37), "a.example", StatCounter::Delivered, 3);
        add(&store, hour(12, 9), "a.example", StatCounter::Accepted, 1);
        store.flush().await;
        store.flush().await;
        let row = only(hourly_of_day(&store, 12).await);
        assert_eq!(row.period_start, hour(12, 9));
        assert_eq!(row.counts, StatCounts::new([1, 5, 0, 0, 0, 0, 0, 0, 0]));
    }

    async fn concurrent_adds_and_flushes_lose_nothing(store) {
        let is_done = AtomicBool::new(false);
        let flush_until_done = async {
            while !is_done.load(Ordering::Acquire) {
                store.flush().await;
                tokio::task::yield_now().await;
            }
        };
        let add_from_threads = async {
            tokio::task::block_in_place(|| {
                std::thread::scope(|scope| {
                    for _ in 0..4 {
                        scope.spawn(|| {
                            for _ in 0..5000 {
                                add(&store, hour(12, 9), "a.example", StatCounter::Accepted, 1);
                                add(&store, hour(12, 9), "b.example", StatCounter::Accepted, 2);
                            }
                        });
                    }
                });
            });
            is_done.store(true, Ordering::Release);
        };
        tokio::join!(flush_until_done, add_from_threads);
        store.flush().await;
        assert_eq!(accepted(&hourly_of_day(&store, 12).await), [("a.example", 20_000), ("b.example", 40_000)]);
    }

    async fn domains_beyond_the_top_ones_are_counted_together(store) {
        let retention = RetentionOptions { recipient_domain_top_n_hourly: 3, ..RetentionOptions::default() };
        let store = with_retention(store, retention).await;
        for (domain, count) in [("d1", 100), ("d2", 90), ("d3", 80), ("d4", 10), ("d5", 5), ("d6", 1)] {
            add(&store, hour(12, 9), domain, StatCounter::Accepted, count);
        }

        store.flush().await;
        assert_eq!(accepted(&hourly_of_day(&store, 12).await), [("d1", 100), ("d2", 90), ("d3", 80), ("other", 16)]);
    }

    async fn the_top_domains_belong_to_one_sending_domain_and_tenant(store) {
        let retention = RetentionOptions { recipient_domain_top_n_hourly: 1, ..RetentionOptions::default() };
        let store = with_retention(store, retention).await;
        for (tenant_id, sending_domain, recipient_domain, count) in [
            (TENANT_A, "s1.example", "x.example", 5),
            (TENANT_A, "s1.example", "y.example", 2),
            (TENANT_A, "s2.example", "x.example", 5),
            (TENANT_B, "s1.example", "y.example", 2),
        ] {
            let key = series(hour(12, 9), tenant_id, sending_domain, recipient_domain);
            store.statistics.add(key, StatCounter::Accepted, count);
        }

        store.flush().await;
        let found = hourly_of_day(&store, 12).await;
        let mut found: Vec<_> = found
            .iter()
            .map(|row| (row.tenant_id, row.sending_domain.as_str(), row.recipient_domain.as_str(), row.counts.total()))
            .collect();
        found.sort_unstable();
        assert_eq!(
            found,
            [
                (TENANT_A, "s1.example", "other", 2),
                (TENANT_A, "s1.example", "x.example", 5),
                (TENANT_A, "s2.example", "x.example", 5),
                (TENANT_B, "s1.example", "y.example", 2),
            ]
        );
    }

    async fn a_domain_keeps_the_series_it_has(store) {
        let retention = RetentionOptions { recipient_domain_top_n_hourly: 1, ..RetentionOptions::default() };
        let store = with_retention(store, retention).await;
        add(&store, hour(12, 9), "first.example", StatCounter::Accepted, 1);
        store.flush().await;
        add(&store, hour(12, 9), "second.example", StatCounter::Accepted, 50);
        add(&store, hour(12, 9), "first.example", StatCounter::Accepted, 1);
        store.flush().await;
        assert_eq!(accepted(&hourly_of_day(&store, 12).await), [("first.example", 2), ("other", 50)]);
    }

    async fn the_series_of_an_hour_are_capped(store) {
        let retention = RetentionOptions {
            max_series_per_hour: 5,
            recipient_domain_top_n_hourly: 100,
            ..RetentionOptions::default()
        };
        let store = with_retention(store, retention).await;
        for number in 0..12 {
            add(&store, hour(12, 9), &format!("d{number:02}"), StatCounter::Accepted, 100 - number);
        }

        store.flush().await;
        let expected = [("d00", 100), ("d01", 99), ("d02", 98), ("d03", 97), ("d04", 96), ("other", 644)];
        assert_eq!(accepted(&hourly_of_day(&store, 12).await), expected);
    }

    async fn complete_days_are_rolled_up_to_their_top_domains(store) {
        let retention = RetentionOptions { recipient_domain_top_n_daily: 2, ..RetentionOptions::default() };
        let store = with_retention(store, retention).await;
        seed_two_complete_days_and_today(&store).await;
        store.maintain().await;
        let ninth = daily_of_day(&store, 9).await;
        assert!(ninth.iter().all(|row| row.period == StatPeriod::Day && row.period_start == hour(9, 0)));
        assert_eq!(accepted(&ninth), [("a.example", 15), ("b.example", 7), ("other", 4)]);
        let first = ninth.iter().find(|row| row.recipient_domain == "a.example").expect("the first domain");
        assert_eq!(first.counts.get(StatCounter::Delivered), 4);
        for (day, count) in [(10, 3), (11, 0), (12, 0)] {
            assert_eq!(daily_of_day(&store, day).await.len(), count, "{day}");
        }

        assert_eq!(hourly_of_day(&store, 9).await.len(), 5);
    }

    async fn a_rollup_repeats_without_change_and_takes_new_days_later(store) {
        seed_two_complete_days_and_today(&store).await;
        store.maintain().await;
        let first = rows(&store, hour(9, 0), hour(11, 0), StatPeriod::Day).await;
        store.maintain().await;
        assert_eq!(rows(&store, hour(9, 0), hour(11, 0), StatPeriod::Day).await, first);
        store.clock.advance(DAY);
        store.maintain().await;
        assert_eq!(accepted(&daily_of_day(&store, 12).await), [("a.example", 99)]);
    }

    async fn expired_rows_are_deleted_after_their_rollup(store) {
        let retention = RetentionOptions { stats_hourly_days: 2, ..RetentionOptions::default() };
        let store = with_retention(store, retention).await;
        seed_two_complete_days_and_today(&store).await;
        store.maintain().await;
        assert!(hourly_of_day(&store, 9).await.is_empty());
        assert!(!hourly_of_day(&store, 10).await.is_empty());
        assert!(!daily_of_day(&store, 9).await.is_empty());
    }

    async fn expired_daily_rows_are_deleted(store) {
        let retention = RetentionOptions { stats_daily_days: 2, ..RetentionOptions::default() };
        let store = with_retention(store, retention).await;
        seed_two_complete_days_and_today(&store).await;
        store.maintain().await;
        assert!(daily_of_day(&store, 9).await.is_empty());
        assert!(!daily_of_day(&store, 10).await.is_empty());
    }

    async fn rows_without_a_limit_are_kept(store) {
        let retention = RetentionOptions { stats_hourly_days: 0, stats_daily_days: 0, ..RetentionOptions::default() };
        let store = with_retention(store, retention).await;
        seed_two_complete_days_and_today(&store).await;
        store.clock.advance(3000 * DAY);
        store.maintain().await;
        assert_eq!(hourly_of_day(&store, 9).await.len(), 5);
        for day in [9, 10] {
            assert!(!daily_of_day(&store, day).await.is_empty());
        }
    }

    async fn only_the_newest_recent_events_are_kept(store) {
        let store = store.reopen_with(|options| options.history.recent_events = 5).await;
        for number in 0..12 {
            let tenant_id = if number % 2 == 0 { TENANT_A } else { TENANT_B };
            let message = store.message_to(&[format!("u{number}@d{number}.example").as_str()]);
            store.accept(AcceptedMessage { tenant_id, ..message }).await;
        }

        for delivery in store.claim().await {
            store.clock.advance(std::time::Duration::from_secs(1));
            store.record(&delivery, DeliveryOutcome::Delivered).await;
            store.flush().await;
        }

        let events = store.recent_events(None, 100).await;
        assert_eq!(events.len(), 5);
        assert!(events.windows(2).all(|pair| pair[0].at > pair[1].at));
        assert_eq!(store.recent_events(None, 2).await, events[..2]);
        assert!(store.recent_events(Some(TENANT_A), 100).await.iter().all(|event| event.tenant_id == TENANT_A));
    }

    async fn recent_events_can_be_turned_off(store) {
        let store = store.reopen_with(|options| options.history.recent_events = 0).await;
        store.accept(store.message()).await;
        let delivery = store.claim_one().await;
        store.record(&delivery, DeliveryOutcome::Delivered).await;
        store.flush().await;
        assert!(store.recent_events(None, 100).await.is_empty());
    }
}

on_persistent_stores! {
    async fn a_store_refuses_to_open_with_options_out_of_range(store) {
        let mistakes: [fn(&mut StorageOptions); 4] = [
            |options| options.content.retention_days = 5,
            |options| options.content.retention_days = 31,
            |options| options.queue.max_lifetime = std::time::Duration::ZERO,
            |options| options.retention.max_series_per_hour = 0,
        ];
        let mut options = store.options.clone();
        store.close().await;
        for mistake in mistakes {
            let correct = options.clone();
            mistake(&mut options);
            let opened = eggmail_storage::Storage::open(options, eggmail_storage::StorageEnvironment::default()).await;
            let error = opened.err().expect("the options are refused");
            assert_eq!(error.kind(), StorageErrorKind::InvalidInput);
            options = correct;
        }
    }

    async fn counters_survive_a_restart_and_a_clean_close_saves_them(store) {
        add(&store, hour(12, 9), "a.example", StatCounter::Accepted, 3);
        let store = store.reopen().await;
        add(&store, hour(12, 9), "a.example", StatCounter::Accepted, 4);
        store.flush().await;
        assert_eq!(accepted(&hourly_of_day(&store, 12).await), [("a.example", 7)]);
        store.clock.advance(HOUR);
    }
}
