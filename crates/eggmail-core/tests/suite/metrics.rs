use eggmail_core::metrics::{
    Counter, Gauge, Histogram, Instrument, MAX_SERIES_PER_METRIC, dropped_measurements,
};

#[test]
fn a_counter_without_labels_has_one_series_from_the_start() {
    static COUNTER: Counter = Counter::new("test.plain", "{thing}", "Things");
    assert_eq!(COUNTER.series()[0].value, 0);
    COUNTER.add(2);
    COUNTER.add(3);
    assert_eq!(COUNTER.series().len(), 1);
    assert_eq!(COUNTER.series()[0].value, 5);
    assert_eq!(Instrument::Counter(&COUNTER).description().name, "test.plain");
}

#[test]
fn each_combination_of_label_values_has_its_own_series() {
    static COUNTER: Counter = Counter::labeled("test.labeled", "{thing}", "Things", &["kind", "outcome"]);
    assert!(COUNTER.series().is_empty());
    COUNTER.add_for(&["a", "ok"], 1);
    COUNTER.add_for(&["a", "failed"], 2);
    COUNTER.add_for(&["a", "ok"], 4);
    let series: Vec<_> = COUNTER.series().into_iter().map(|series| (series.label_values, series.value)).collect();
    assert_eq!(series, [(vec!["a".to_owned(), "ok".to_owned()], 5), (vec!["a".to_owned(), "failed".to_owned()], 2)]);
}

#[test]
fn the_number_of_series_is_limited() {
    static COUNTER: Counter = Counter::labeled("test.many", "{thing}", "Things", &["name"]);
    let dropped_before = dropped_measurements();
    for number in 0..MAX_SERIES_PER_METRIC + 7 {
        COUNTER.add_for(&[number.to_string().as_str()], 1);
    }

    COUNTER.add_for(&["0"], 1);
    assert_eq!(COUNTER.series().len(), MAX_SERIES_PER_METRIC);
    assert_eq!(COUNTER.series()[0].value, 2);
    assert_eq!(dropped_measurements() - dropped_before, 7);
}

#[test]
fn a_raised_gauge_goes_down_by_itself() {
    static GAUGE: Gauge = Gauge::new("test.gauge", "{thing}", "Things");
    let first = GAUGE.raised();
    let second = GAUGE.raised();
    assert_eq!(GAUGE.series()[0].value, 2);
    drop(first);
    assert_eq!(GAUGE.series()[0].value, 1);
    drop(second);
    assert_eq!(GAUGE.series()[0].value, 0);
}

#[test]
fn a_histogram_counts_each_value_in_the_bucket_it_fits() {
    static HISTOGRAM: Histogram = Histogram::of_counts("test.sizes", "{thing}", "Sizes", &[]);
    for value in [0.0, 1.0, 1.5, 2.0, 4000.0, 5000.0, 5001.0] {
        HISTOGRAM.record(value);
    }

    let distribution = &HISTOGRAM.series()[0].value;
    assert_eq!(distribution.counts, [2, 2, 0, 0, 0, 0, 0, 0, 0, 0, 0, 2, 1]);
    assert_eq!(distribution.total(), 7);
    assert!((distribution.sum - 14005.5).abs() < f64::EPSILON);
}
