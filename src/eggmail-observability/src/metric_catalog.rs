use std::sync::Arc;

use eggmail_core::metrics::{Description, Distribution, Instrument, Series, dropped_measurements};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Number {
    Integer(i64),
    Decimal(f64),
}

impl From<i64> for Number {
    fn from(value: i64) -> Self {
        Self::Integer(value)
    }
}

impl From<u64> for Number {
    fn from(value: u64) -> Self {
        Self::Integer(i64::try_from(value).unwrap_or(i64::MAX))
    }
}

impl From<usize> for Number {
    fn from(value: usize) -> Self {
        Self::Integer(i64::try_from(value).unwrap_or(i64::MAX))
    }
}

impl From<f64> for Number {
    fn from(value: f64) -> Self {
        Self::Decimal(value)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Readings {
    Counter(Vec<Series<Number>>),
    Gauge(Vec<Series<Number>>),
    Histogram(Vec<Series<Distribution>>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct MetricReading {
    pub description: Description,
    pub readings: Readings,
}

type Observation = dyn Fn() -> Vec<Series<Number>> + Send + Sync;

#[derive(Clone)]
pub struct ObservedMetric {
    description: Description,
    is_counter: bool,
    observe: Arc<Observation>,
}

impl ObservedMetric {
    pub fn gauge(
        description: Description,
        observe: impl Fn() -> Vec<Series<Number>> + Send + Sync + 'static,
    ) -> Self {
        Self { description, is_counter: false, observe: Arc::new(observe) }
    }

    pub fn counter(
        description: Description,
        observe: impl Fn() -> Vec<Series<Number>> + Send + Sync + 'static,
    ) -> Self {
        Self { description, is_counter: true, observe: Arc::new(observe) }
    }

    fn read(&self) -> MetricReading {
        let series = (self.observe)();
        let readings = if self.is_counter { Readings::Counter(series) } else { Readings::Gauge(series) };
        MetricReading { description: self.description, readings }
    }
}

pub fn single(value: impl Into<Number>) -> Vec<Series<Number>> {
    vec![Series { label_values: Vec::new(), value: value.into() }]
}

pub fn labeled(label: &str, value: impl Into<Number>) -> Series<Number> {
    Series { label_values: vec![label.to_owned()], value: value.into() }
}

type Preparation = dyn Fn() + Send + Sync;

const DROPPED_MEASUREMENTS: Description = Description {
    name: "eggmail.exporter.dropped_series",
    unit: "{measurement}",
    help: "Measurements refused because a metric reached its series limit; a label is unbounded somewhere",
    labels: &[],
};

#[derive(Default)]
pub struct MetricCatalog {
    instruments: Vec<Instrument>,
    observed: Vec<ObservedMetric>,
    preparations: Vec<Box<Preparation>>,
}

impl MetricCatalog {
    #[must_use]
    pub fn with_instruments(mut self, instruments: &[Instrument]) -> Self {
        self.instruments.extend_from_slice(instruments);
        self
    }

    #[must_use]
    pub fn with_observed(mut self, metrics: impl IntoIterator<Item = ObservedMetric>) -> Self {
        self.observed.extend(metrics);
        self
    }

    #[must_use]
    pub fn prepared_by(mut self, preparation: impl Fn() + Send + Sync + 'static) -> Self {
        self.preparations.push(Box::new(preparation));
        self
    }

    pub fn read(&self) -> Vec<MetricReading> {
        let mut readings = self.read_even_without_series();
        readings.retain(MetricReading::has_series);
        readings
    }

    pub fn read_even_without_series(&self) -> Vec<MetricReading> {
        for prepare in &self.preparations {
            prepare();
        }

        let instruments = self.instruments.iter().map(|instrument| reading_of(*instrument));
        let mut readings: Vec<_> = instruments.chain(self.observed.iter().map(ObservedMetric::read)).collect();
        let dropped = Some(dropped_measurements()).filter(|dropped| *dropped > 0);
        readings.push(MetricReading {
            description: DROPPED_MEASUREMENTS,
            readings: Readings::Counter(dropped.map(single).unwrap_or_default()),
        });
        readings
    }
}

impl MetricReading {
    fn has_series(&self) -> bool {
        match &self.readings {
            Readings::Counter(series) | Readings::Gauge(series) => !series.is_empty(),
            Readings::Histogram(series) => !series.is_empty(),
        }
    }
}

fn reading_of(instrument: Instrument) -> MetricReading {
    let readings = match instrument {
        Instrument::Counter(counter) => Readings::Counter(numbers(counter.series())),
        Instrument::Gauge(gauge) => Readings::Gauge(numbers(gauge.series())),
        Instrument::Histogram(histogram) => Readings::Histogram(histogram.series()),
    };
    MetricReading { description: *instrument.description(), readings }
}

fn numbers<V: Into<Number>>(series: Vec<Series<V>>) -> Vec<Series<Number>> {
    let number = |series: Series<V>| Series { label_values: series.label_values, value: series.value.into() };
    series.into_iter().map(number).collect()
}
