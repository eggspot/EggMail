use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

pub const MAX_SERIES_PER_METRIC: usize = 1000;

pub const SECONDS_BOUNDS: [f64; 15] =
    [0.001, 0.0025, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1.0, 2.5, 5.0, 10.0, 30.0, 60.0];

pub const COUNT_BOUNDS: [f64; 12] =
    [1.0, 2.0, 5.0, 10.0, 25.0, 50.0, 100.0, 250.0, 500.0, 1000.0, 2500.0, 5000.0];

const MAX_BUCKETS: usize = 16;

static DROPPED_MEASUREMENTS: AtomicU64 = AtomicU64::new(0);

pub fn dropped_measurements() -> u64 {
    DROPPED_MEASUREMENTS.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Description {
    pub name: &'static str,
    pub unit: &'static str,
    pub help: &'static str,
    pub labels: &'static [&'static str],
}

#[derive(Debug, Clone, PartialEq)]
pub struct Series<V> {
    pub label_values: Vec<String>,
    pub value: V,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Distribution {
    pub bounds: &'static [f64],
    pub counts: Vec<u64>,
    pub sum: f64,
}

impl Distribution {
    pub fn total(&self) -> u64 {
        self.counts.iter().sum()
    }
}

#[derive(Clone, Copy)]
pub enum Instrument {
    Counter(&'static Counter),
    Gauge(&'static Gauge),
    Histogram(&'static Histogram),
}

impl Instrument {
    pub fn description(self) -> &'static Description {
        match self {
            Self::Counter(counter) => &counter.description,
            Self::Gauge(gauge) => &gauge.description,
            Self::Histogram(histogram) => &histogram.description,
        }
    }
}

pub struct Counter {
    description: Description,
    series: SeriesSet<AtomicU64>,
}

impl Counter {
    pub const fn new(name: &'static str, unit: &'static str, help: &'static str) -> Self {
        Self::labeled(name, unit, help, &[])
    }

    pub const fn labeled(
        name: &'static str,
        unit: &'static str,
        help: &'static str,
        labels: &'static [&'static str],
    ) -> Self {
        let description = Description { name, unit, help, labels };
        Self { description, series: SeriesSet::new(AtomicU64::new(0)) }
    }

    pub fn add(&self, amount: u64) {
        self.add_for(&[], amount);
    }

    pub fn add_for(&self, label_values: &[&str], amount: u64) {
        self.series.record(&self.description, label_values, |total| {
            total.fetch_add(amount, Ordering::Relaxed);
        });
    }

    pub fn series(&self) -> Vec<Series<u64>> {
        self.series.snapshot(&self.description, |total| total.load(Ordering::Relaxed))
    }
}

pub struct Gauge {
    description: Description,
    series: SeriesSet<AtomicI64>,
}

impl Gauge {
    pub const fn new(name: &'static str, unit: &'static str, help: &'static str) -> Self {
        Self::labeled(name, unit, help, &[])
    }

    pub const fn labeled(
        name: &'static str,
        unit: &'static str,
        help: &'static str,
        labels: &'static [&'static str],
    ) -> Self {
        let description = Description { name, unit, help, labels };
        Self { description, series: SeriesSet::new(AtomicI64::new(0)) }
    }

    pub fn add(&self, amount: i64) {
        self.series.record(&self.description, &[], |value| {
            value.fetch_add(amount, Ordering::Relaxed);
        });
    }

    pub fn set_for(&self, label_values: &[&str], amount: i64) {
        self.series.record(&self.description, label_values, |value| value.store(amount, Ordering::Relaxed));
    }

    pub fn raised(&'static self) -> RaisedGauge {
        self.add(1);
        RaisedGauge { gauge: self }
    }

    pub fn series(&self) -> Vec<Series<i64>> {
        self.series.snapshot(&self.description, |value| value.load(Ordering::Relaxed))
    }
}

#[must_use = "the gauge goes down again when this is dropped"]
pub struct RaisedGauge {
    gauge: &'static Gauge,
}

impl Drop for RaisedGauge {
    fn drop(&mut self) {
        self.gauge.add(-1);
    }
}

pub struct Histogram {
    description: Description,
    bounds: &'static [f64],
    series: SeriesSet<Buckets>,
}

impl Histogram {
    pub const fn of_seconds(name: &'static str, help: &'static str, labels: &'static [&'static str]) -> Self {
        Self::new(Description { name, unit: "s", help, labels }, &SECONDS_BOUNDS)
    }

    pub const fn of_counts(
        name: &'static str,
        unit: &'static str,
        help: &'static str,
        labels: &'static [&'static str],
    ) -> Self {
        Self::new(Description { name, unit, help, labels }, &COUNT_BOUNDS)
    }

    const fn new(description: Description, bounds: &'static [f64]) -> Self {
        assert!(bounds.len() < MAX_BUCKETS, "a histogram has at most 15 bounds");
        Self { description, bounds, series: SeriesSet::new(Buckets::new()) }
    }

    pub fn record(&self, value: f64) {
        self.record_for(&[], value);
    }

    pub fn record_for(&self, label_values: &[&str], value: f64) {
        let bucket = self.bounds.partition_point(|bound| *bound < value);
        self.series.record(&self.description, label_values, |buckets| buckets.add(bucket, value));
    }

    pub fn series(&self) -> Vec<Series<Distribution>> {
        self.series.snapshot(&self.description, |buckets| buckets.distribution(self.bounds))
    }
}

struct Buckets {
    counts: [AtomicU64; MAX_BUCKETS],
    sum_bits: AtomicU64,
}

impl Buckets {
    const fn new() -> Self {
        Self { counts: [const { AtomicU64::new(0) }; MAX_BUCKETS], sum_bits: AtomicU64::new(0) }
    }

    fn add(&self, bucket: usize, value: f64) {
        self.counts[bucket].fetch_add(1, Ordering::Relaxed);
        let _ = self.sum_bits.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |bits| {
            Some((f64::from_bits(bits) + value).to_bits())
        });
    }

    fn distribution(&self, bounds: &'static [f64]) -> Distribution {
        Distribution {
            bounds,
            counts: self.counts[..=bounds.len()].iter().map(|count| count.load(Ordering::Relaxed)).collect(),
            sum: f64::from_bits(self.sum_bits.load(Ordering::Relaxed)),
        }
    }
}

impl Default for Buckets {
    fn default() -> Self {
        Self::new()
    }
}

type LabeledValue<T> = (Vec<String>, Arc<T>);

struct SeriesSet<T> {
    unlabeled: T,
    labeled: RwLock<Vec<LabeledValue<T>>>,
}

impl<T> SeriesSet<T> {
    const fn new(unlabeled: T) -> Self {
        Self { unlabeled, labeled: RwLock::new(Vec::new()) }
    }

    fn snapshot<V>(&self, description: &Description, read: impl Fn(&T) -> V) -> Vec<Series<V>> {
        if description.labels.is_empty() {
            return vec![Series { label_values: Vec::new(), value: read(&self.unlabeled) }];
        }

        let labeled = self.labeled.read().unwrap_or_else(PoisonError::into_inner);
        labeled
            .iter()
            .map(|(label_values, value)| Series { label_values: label_values.clone(), value: read(value) })
            .collect()
    }
}

impl<T: Default> SeriesSet<T> {
    fn record(&self, description: &Description, label_values: &[&str], update: impl FnOnce(&T)) {
        debug_assert_eq!(description.labels.len(), label_values.len(), "{} has other labels", description.name);
        if label_values.is_empty() {
            update(&self.unlabeled);
            return;
        }

        match self.find(label_values).or_else(|| self.find_or_add(label_values)) {
            Some(value) => update(&value),
            None => {
                DROPPED_MEASUREMENTS.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn find(&self, label_values: &[&str]) -> Option<Arc<T>> {
        value_of(&self.labeled.read().unwrap_or_else(PoisonError::into_inner), label_values)
    }

    fn find_or_add(&self, label_values: &[&str]) -> Option<Arc<T>> {
        let mut labeled = self.labeled.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(value) = value_of(&labeled, label_values) {
            return Some(value);
        }

        if labeled.len() >= MAX_SERIES_PER_METRIC {
            return None;
        }

        let value = Arc::new(T::default());
        labeled.push((label_values.iter().map(|text| (*text).to_owned()).collect(), Arc::clone(&value)));
        Some(value)
    }
}

fn value_of<T>(labeled: &[LabeledValue<T>], label_values: &[&str]) -> Option<Arc<T>> {
    labeled.iter().find(|(existing, _)| existing.as_slice() == label_values).map(|(_, value)| Arc::clone(value))
}
