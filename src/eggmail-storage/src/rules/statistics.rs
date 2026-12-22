use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Mutex, PoisonError};

use time::{Duration, OffsetDateTime};
use uuid::Uuid;

use crate::instants;
use crate::options::{HistoryOptions, RetentionOptions};
use crate::records::{RecentEvent, StatCounter, StatCounts, StatKey};

pub const OTHER_DOMAIN: &str = "other";

const SMALLEST_SERIES_CAP: usize = 1024;
const IDLE_HOURS_KEPT: i64 = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatDelta {
    pub key: StatKey,
    pub counts: StatCounts,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StatSeries {
    pub tenant_id: Uuid,
    pub sending_domain: String,
    pub recipient_domain: String,
}

pub struct StatsAggregator {
    series: Mutex<HashMap<StatKey, StatCounts>>,
    recent: Mutex<VecDeque<RecentEvent>>,
    series_cap: usize,
    recent_cap: usize,
}

impl StatsAggregator {
    pub fn new(retention: &RetentionOptions, history: &HistoryOptions) -> Self {
        Self {
            series: Mutex::default(),
            recent: Mutex::default(),
            series_cap: retention.max_series_per_hour.saturating_mul(4).max(SMALLEST_SERIES_CAP),
            recent_cap: history.recent_events,
        }
    }

    pub fn add(&self, key: StatKey, counter: StatCounter, count: i64) {
        self.add_counts(key, &StatCounts::of(counter, count));
    }

    pub fn add_recent(&self, event: RecentEvent) {
        if self.recent_cap == 0 {
            return;
        }

        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        recent.push_back(event);
        if recent.len() > self.recent_cap * 2 {
            recent.pop_front();
        }
    }

    pub fn drain(&self, now: OffsetDateTime) -> Vec<StatDelta> {
        let forget_before = instants::hour_start(now) - Duration::hours(IDLE_HOURS_KEPT);
        let mut series = self.series.lock().unwrap_or_else(PoisonError::into_inner);
        let mut deltas = Vec::new();
        series.retain(|key, counts| {
            let taken = std::mem::take(counts);
            if taken.is_empty() {
                return key.hour_start >= forget_before;
            }

            deltas.push(StatDelta { key: key.clone(), counts: taken });
            true
        });
        deltas
    }

    pub fn restore(&self, deltas: Vec<StatDelta>) {
        for delta in deltas {
            self.add_counts(delta.key, &delta.counts);
        }
    }

    pub fn drain_recent(&self) -> Vec<RecentEvent> {
        self.recent.lock().unwrap_or_else(PoisonError::into_inner).drain(..).collect()
    }

    pub fn restore_recent(&self, events: Vec<RecentEvent>) {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        for event in events.into_iter().rev() {
            if recent.len() >= self.recent_cap * 2 {
                break;
            }

            recent.push_front(event);
        }
    }

    fn add_counts(&self, mut key: StatKey, counts: &StatCounts) {
        key.hour_start = instants::hour_start(key.hour_start);
        let mut series = self.series.lock().unwrap_or_else(PoisonError::into_inner);
        if series.len() >= self.series_cap && !series.contains_key(&key) {
            OTHER_DOMAIN.clone_into(&mut key.recipient_domain);
        }

        series.entry(key).or_default().add(counts);
    }
}

#[derive(Debug, Default)]
struct KnownSeries {
    recipient_domains: HashMap<(Uuid, String), HashSet<String>>,
    count: usize,
}

impl KnownSeries {
    fn insert(&mut self, tenant_id: Uuid, sending_domain: &str, recipient_domain: &str) {
        let domains = self.recipient_domains.entry((tenant_id, sending_domain.to_owned())).or_default();
        if domains.insert(recipient_domain.to_owned()) {
            self.count += 1;
        }
    }

    fn bucket_of(&mut self, key: &StatKey, top_n: usize, max_series: usize) -> String {
        let series_count = self.count;
        let domains = self.recipient_domains.entry((key.tenant_id, key.sending_domain.clone())).or_default();
        let named = domains.iter().filter(|domain| *domain != OTHER_DOMAIN).count();
        let fits = domains.contains(&key.recipient_domain) || (named < top_n && series_count < max_series);
        let domain = if fits { key.recipient_domain.clone() } else { OTHER_DOMAIN.to_owned() };
        if domains.insert(domain.clone()) {
            self.count += 1;
        }

        domain
    }
}

pub struct StatsBucketer {
    top_n: usize,
    max_series: usize,
    hours: BTreeMap<OffsetDateTime, KnownSeries>,
}

impl StatsBucketer {
    pub fn new(retention: &RetentionOptions) -> Self {
        Self {
            top_n: retention.recipient_domain_top_n_hourly,
            max_series: retention.max_series_per_hour,
            hours: BTreeMap::new(),
        }
    }

    pub fn reset(&mut self) {
        self.hours.clear();
    }

    pub fn unknown_hours(&self, deltas: &[StatDelta]) -> Vec<OffsetDateTime> {
        let mut hours: Vec<OffsetDateTime> = deltas
            .iter()
            .map(|delta| delta.key.hour_start)
            .filter(|hour_start| !self.hours.contains_key(hour_start))
            .collect();
        hours.sort_unstable();
        hours.dedup();
        hours
    }

    pub fn learn_hour(&mut self, hour_start: OffsetDateTime, existing: Vec<StatSeries>) {
        let mut known = KnownSeries::default();
        for series in existing {
            known.insert(series.tenant_id, &series.sending_domain, &series.recipient_domain);
        }

        self.hours.insert(hour_start, known);
    }

    pub fn apply(&mut self, mut deltas: Vec<StatDelta>) -> Vec<StatDelta> {
        deltas.sort_by(|a, b| {
            let rank = |delta: &StatDelta| (delta.key.hour_start, Reverse(delta.counts.total()));
            rank(a).cmp(&rank(b)).then_with(|| a.key.recipient_domain.cmp(&b.key.recipient_domain))
        });
        let mut merged: Vec<StatDelta> = Vec::with_capacity(deltas.len());
        let mut positions: HashMap<StatKey, usize> = HashMap::with_capacity(deltas.len());
        for mut delta in deltas {
            let known = self.hours.entry(delta.key.hour_start).or_default();
            delta.key.recipient_domain = known.bucket_of(&delta.key, self.top_n, self.max_series);
            if let Some(position) = positions.get(&delta.key) {
                merged[*position].counts.add(&delta.counts);
            } else {
                positions.insert(delta.key.clone(), merged.len());
                merged.push(delta);
            }
        }

        self.forget_old_hours();
        merged
    }

    fn forget_old_hours(&mut self) {
        if let Some(newest) = self.hours.last_key_value().map(|(hour_start, _)| *hour_start) {
            self.hours = self.hours.split_off(&(newest - Duration::hours(2)));
        }
    }
}

pub fn days_to_roll_up(now: OffsetDateTime, watermark: Option<i64>, first_hourly_day: Option<i64>) -> (i64, i64) {
    let last = instants::day_number(now - Duration::hours(1)) - 1;
    let first = watermark.map_or_else(|| first_hourly_day.unwrap_or(last + 1), |day| day + 1);
    (first, last)
}

pub fn day_cutoff(now: OffsetDateTime, days: u32) -> Option<i64> {
    (days > 0).then(|| instants::day_number(instants::days_before(now, days)))
}

pub fn instant_cutoff(now: OffsetDateTime, days: u32) -> Option<OffsetDateTime> {
    (days > 0).then(|| instants::normalize(instants::days_before(now, days)))
}

pub fn period_cutoff(now: OffsetDateTime, days: u32) -> Option<OffsetDateTime> {
    day_cutoff(now, days).map(instants::day_start)
}
