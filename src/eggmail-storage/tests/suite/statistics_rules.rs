use eggmail_storage::instants;
use eggmail_storage::options::{HistoryOptions, RetentionOptions, StorageOptions};
use eggmail_storage::records::{RecentEvent, StatCounter, StatCounts, StatKey};
use eggmail_storage::rules::statistics::{
    StatDelta, StatSeries, StatsAggregator, StatsBucketer, day_cutoff, days_to_roll_up, instant_cutoff, period_cutoff,
};
use time::macros::datetime;
use time::{Duration, OffsetDateTime};

use crate::harness::TENANT_A;

const HOUR_START: OffsetDateTime = datetime!(2026-10-12 09:00 UTC);
const NOW: OffsetDateTime = datetime!(2026-10-12 12:30 UTC);

fn series(at: OffsetDateTime, recipient_domain: &str) -> StatKey {
    StatKey {
        hour_start: at,
        tenant_id: TENANT_A,
        sending_domain: "s.example".to_owned(),
        recipient_domain: recipient_domain.to_owned(),
    }
}

fn aggregator(max_series_per_hour: usize, recent_events: usize) -> StatsAggregator {
    let retention = RetentionOptions { max_series_per_hour, ..RetentionOptions::default() };
    StatsAggregator::new(&retention, &HistoryOptions { recent_events, ..HistoryOptions::default() })
}

fn event(second: i64) -> RecentEvent {
    RecentEvent {
        at: HOUR_START + Duration::seconds(second),
        tenant_id: TENANT_A,
        event_type: "delivered".to_owned(),
        recipient_domain: "d.example".to_owned(),
        detail: None,
    }
}

fn bucketed(top: usize, existing: &[&str], accepted: &[(&str, i64)]) -> Vec<(String, i64)> {
    let retention = RetentionOptions { recipient_domain_top_n_hourly: top, ..RetentionOptions::default() };
    let mut bucketer = StatsBucketer::new(&retention);
    let deltas: Vec<StatDelta> = accepted
        .iter()
        .map(|(domain, count)| StatDelta {
            key: series(HOUR_START, domain),
            counts: StatCounts::of(StatCounter::Accepted, *count),
        })
        .collect();
    assert_eq!(bucketer.unknown_hours(&deltas), [HOUR_START]);
    let existing = existing.iter().map(|domain| StatSeries {
        tenant_id: TENANT_A,
        sending_domain: "s.example".to_owned(),
        recipient_domain: (*domain).to_owned(),
    });
    bucketer.learn_hour(HOUR_START, existing.collect());
    assert!(bucketer.unknown_hours(&deltas).is_empty());
    let mut rows: Vec<(String, i64)> = bucketer
        .apply(deltas)
        .into_iter()
        .map(|delta| (delta.key.recipient_domain, delta.counts.get(StatCounter::Accepted)))
        .collect();
    rows.sort();
    rows
}

#[test]
fn counts_added_by_many_threads_are_taken_once() {
    let counters = aggregator(200_000, 0);
    std::thread::scope(|scope| {
        for _ in 0..8 {
            scope.spawn(|| {
                for _ in 0..10_000 {
                    counters.add(series(HOUR_START, "d.example"), StatCounter::Delivered, 1);
                }
            });
        }
    });
    let taken = counters.drain(HOUR_START);
    assert_eq!(taken.len(), 1);
    assert_eq!(taken[0].counts, StatCounts::of(StatCounter::Delivered, 80_000));
    assert!(counters.drain(HOUR_START).is_empty());
}

#[test]
fn counts_that_could_not_be_saved_are_put_back() {
    let counters = aggregator(200_000, 0);
    counters.add(series(HOUR_START, "d.example"), StatCounter::Accepted, 5);
    let taken = counters.drain(HOUR_START);
    counters.add(series(HOUR_START, "d.example"), StatCounter::Accepted, 2);
    counters.restore(taken);
    let taken = counters.drain(HOUR_START);
    assert_eq!(taken[0].counts.get(StatCounter::Accepted), 7);
}

#[test]
fn a_count_belongs_to_its_hour() {
    let counters = aggregator(200_000, 0);
    for minute in [0, 41, 59] {
        counters.add(series(HOUR_START + Duration::minutes(minute), "d.example"), StatCounter::Accepted, 1);
    }

    let taken = counters.drain(HOUR_START);
    assert_eq!(taken, [StatDelta {
        key: series(HOUR_START, "d.example"),
        counts: StatCounts::of(StatCounter::Accepted, 3)
    }]);
}

#[test]
fn only_the_newest_recent_events_wait_to_be_saved() {
    let counters = aggregator(200_000, 3);
    for second in 0..20 {
        counters.add_recent(event(second));
    }

    let taken = counters.drain_recent();
    assert!((3..=6).contains(&taken.len()));
    assert_eq!(taken.last(), Some(&event(19)));
    assert!(taken.is_sorted_by_key(|event| event.at));
    assert!(counters.drain_recent().is_empty());

    counters.add_recent(event(20));
    counters.restore_recent(taken);
    let restored = counters.drain_recent();
    assert!(restored.len() <= 6);
    assert_eq!(restored.last(), Some(&event(20)));
    assert!(restored.is_sorted_by_key(|event| event.at));
}

#[test]
fn memory_stays_bounded_when_every_message_has_another_domain() {
    let counters = aggregator(10, 0);
    for number in 0..10_000 {
        counters.add(series(HOUR_START, &format!("d{number}.example")), StatCounter::Accepted, 1);
    }

    let taken = counters.drain(HOUR_START);
    assert!(taken.len() <= 1025, "{} series", taken.len());
    assert_eq!(taken.iter().map(|delta| delta.counts.get(StatCounter::Accepted)).sum::<i64>(), 10_000);
}

#[test]
fn the_largest_domains_of_an_hour_keep_their_names() {
    type Case<'a> = (usize, &'a [&'a str], &'a [(&'a str, i64)], &'a [(&'a str, i64)]);
    let cases: [Case<'_>; 5] = [
        (
            2,
            &[],
            &[("small", 1), ("big", 100), ("mid", 50), ("tiny", 1)],
            &[("big", 100), ("mid", 50), ("other", 2)],
        ),
        (1, &["old"], &[("old", 1), ("new", 100)], &[("old", 1), ("other", 100)]),
        (2, &["other"], &[("a", 3), ("b", 2)], &[("a", 3), ("b", 2)]),
        (2, &[], &[("a", 3), ("b", 2), ("c", 1), ("d", 1)], &[("a", 3), ("b", 2), ("other", 2)]),
        (0, &[], &[("a", 3), ("b", 2)], &[("other", 5)]),
    ];
    for (top, existing, accepted, expected) in cases {
        let expected: Vec<(String, i64)> =
            expected.iter().map(|(domain, count)| ((*domain).to_owned(), *count)).collect();
        assert_eq!(bucketed(top, existing, accepted), expected, "top {top} of {accepted:?}");
    }
}

#[test]
fn only_complete_days_are_rolled_up() {
    let today = instants::day_number(NOW);
    let just_after_midnight = datetime!(2026-10-12 00:30 UTC);
    for (now, watermark, first_day, expected) in [
        (NOW, None, Some(today - 3), (today - 3, today - 1)),
        (NOW, Some(today - 1), None, (today, today - 1)),
        (NOW, None, None, (today, today - 1)),
        (just_after_midnight, None, Some(today - 2), (today - 2, today - 2)),
    ] {
        assert_eq!(days_to_roll_up(now, watermark, first_day), expected, "{now} {watermark:?} {first_day:?}");
    }
}

#[test]
fn a_retention_of_zero_days_has_no_cutoff() {
    assert_eq!((day_cutoff(NOW, 0), instant_cutoff(NOW, 0), period_cutoff(NOW, 0)), (None, None, None));
    assert_eq!(day_cutoff(NOW, 7), Some(instants::day_number(NOW) - 7));
    assert_eq!(instant_cutoff(NOW, 7), Some(datetime!(2026-10-05 12:30 UTC)));
    assert_eq!(period_cutoff(NOW, 7), Some(datetime!(2026-10-05 00:00 UTC)));
}

#[test]
fn options_out_of_range_are_refused() {
    let mistakes: [fn(&mut StorageOptions); 19] = [
        |options| options.content.retention_days = 0,
        |options| options.content.retention_days = 5,
        |options| options.content.retention_days = 31,
        |options| options.retention.max_series_per_hour = 0,
        |options| options.queue.max_lifetime = std::time::Duration::ZERO,
        |options| options.queue.idempotency_key_lifetime = std::time::Duration::ZERO,
        |options| (options.inbound.retention_days, options.inbound.max_retention_days) = (0, 30),
        |options| (options.inbound.retention_days, options.inbound.max_retention_days) = (31, 30),
        |options| options.sqlite.writer_max_batch = 0,
        |options| options.sqlite.writer_queue_capacity = 0,
        |options| options.sqlite.pressure_queue_depth = 0,
        |options| options.sqlite.pressure_commit_p99 = std::time::Duration::ZERO,
        |options| options.sqlite.pressure_window = std::time::Duration::ZERO,
        |options| options.postgres.pressure_sample_interval = std::time::Duration::from_millis(999),
        |options| options.postgres.pressure_window = std::time::Duration::from_secs(4),
        |options| options.postgres.pressure_window = std::time::Duration::from_secs(5 * 4096 + 1),
        |options| options.postgres.pressure_waiting_percent = 0,
        |options| options.postgres.pressure_waiting_percent = 101,
        |options| options.postgres.pressure_sample_interval = std::time::Duration::MAX,
    ];
    for (number, mistake) in mistakes.into_iter().enumerate() {
        let mut options = StorageOptions::default();
        mistake(&mut options);
        assert!(options.validate().is_err(), "mistake {number} is accepted");
    }
}

#[test]
fn options_at_the_edge_of_their_range_are_accepted() {
    let choices: [fn(&mut StorageOptions); 7] = [
        |_| {},
        |options| (options.retention.metadata_days, options.retention.webhook_outbox_days) = (0, 0),
        |options| options.content.retention_days = 6,
        |options| options.content.retention_days = 30,
        |options| (options.inbound.retention_days, options.inbound.max_retention_days) = (0, 0),
        |options| (options.inbound.retention_days, options.inbound.max_retention_days) = (30, 30),
        |options| options.sqlite.pressure_queue_duration = std::time::Duration::ZERO,
    ];
    for (number, choice) in choices.into_iter().enumerate() {
        let mut options = StorageOptions::default();
        choice(&mut options);
        options.validate().unwrap_or_else(|error| panic!("choice {number} is refused: {error}"));
    }
}

#[test]
fn settings_without_a_limit_are_named() {
    assert!(StorageOptions::default().unlimited_retention_settings().is_empty());
    let mut options = StorageOptions::default();
    options.retention.metadata_days = 0;
    options.retention.webhook_outbox_days = 0;
    options.inbound.retention_days = 0;
    let expected = ["Retention:MetadataDays", "Webhooks:OutboxRetentionDays", "Inbound:RetentionDays"];
    assert_eq!(options.unlimited_retention_settings(), expected);
}
