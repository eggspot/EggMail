use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eggmail_core::metrics::{Counter, Description, Gauge, Histogram, Instrument, MAX_SERIES_PER_METRIC};
use eggmail_observability::metric_catalog::{labeled, single};
use eggmail_observability::{MetricCatalog, Number, ObservedMetric, Readings, process_metrics, runtime_metrics};
use tokio::runtime::Handle;

const MEMBERS: Description =
    Description { name: "mta.test.members", unit: "{member}", help: "Members", labels: &["member"] };

fn names_in(catalog: &MetricCatalog) -> Vec<&'static str> {
    catalog.read().iter().map(|reading| reading.description.name).collect()
}

fn values_of(catalog: &MetricCatalog, name: &str) -> Vec<(Vec<String>, Number)> {
    let readings = catalog.read();
    let reading = readings.iter().find(|reading| reading.description.name == name).expect("a reading");
    let (Readings::Counter(series) | Readings::Gauge(series)) = &reading.readings else {
        panic!("{name} has no plain numbers");
    };
    series.iter().map(|series| (series.label_values.clone(), series.value)).collect()
}

#[test]
fn a_reading_holds_the_current_value_of_every_instrument() {
    static SENT: Counter = Counter::new("mta.test.catalog.sent", "{message}", "Sent");
    static OPEN: Gauge = Gauge::new("mta.test.catalog.open", "{session}", "Open");
    static TIME: Histogram = Histogram::of_seconds("mta.test.catalog.time", "Time", &[]);
    static UNUSED: Counter = Counter::labeled("mta.test.catalog.unused", "{x}", "Unused", &["kind"]);
    let catalog = MetricCatalog::default().with_instruments(&[
        Instrument::Counter(&SENT),
        Instrument::Gauge(&OPEN),
        Instrument::Histogram(&TIME),
        Instrument::Counter(&UNUSED),
    ]);
    SENT.add(3);
    OPEN.add(5);
    OPEN.add(-2);
    TIME.record(0.3);
    assert_eq!(names_in(&catalog), ["mta.test.catalog.sent", "mta.test.catalog.open", "mta.test.catalog.time"]);
    assert_eq!(values_of(&catalog, "mta.test.catalog.sent"), [(Vec::new(), Number::Integer(3))]);
    assert_eq!(values_of(&catalog, "mta.test.catalog.open"), [(Vec::new(), Number::Integer(3))]);
}

#[test]
fn an_observed_metric_is_read_anew_each_time_and_vanishes_with_its_last_series() {
    let present = Arc::new(AtomicU64::new(2));
    let observed = Arc::clone(&present);
    let members = move || (0..observed.load(Ordering::SeqCst)).map(|id| labeled(&id.to_string(), id)).collect();
    let catalog = MetricCatalog::default().with_observed([ObservedMetric::gauge(MEMBERS, members)]);
    assert_eq!(values_of(&catalog, MEMBERS.name).len(), 2);
    present.store(1, Ordering::SeqCst);
    assert_eq!(values_of(&catalog, MEMBERS.name), [(vec!["0".to_owned()], Number::Integer(0))]);
    present.store(0, Ordering::SeqCst);
    assert!(names_in(&catalog).is_empty());
}

#[test]
fn gauges_that_are_set_on_demand_are_brought_up_to_date_before_they_are_read() {
    static DEPTH: Gauge = Gauge::labeled("mta.test.catalog.depth", "{command}", "Depth", &["file"]);
    let catalog = MetricCatalog::default()
        .with_instruments(&[Instrument::Gauge(&DEPTH)])
        .prepared_by(|| DEPTH.set_for(&["queue"], 7));
    let expected = [(vec!["queue".to_owned()], Number::Integer(7))];
    assert_eq!(values_of(&catalog, "mta.test.catalog.depth"), expected);
}

#[test]
fn measurements_beyond_the_series_limit_are_reported_as_a_metric_of_their_own() {
    static BY_USER: Counter = Counter::labeled("mta.test.catalog.by_user", "{event}", "By user", &["user"]);
    for user in 0..MAX_SERIES_PER_METRIC + 10 {
        BY_USER.add_for(&[&format!("u{user}")], 1);
    }

    BY_USER.add_for(&["u0"], 1);
    let catalog = MetricCatalog::default().with_instruments(&[Instrument::Counter(&BY_USER)]);
    let series = values_of(&catalog, "mta.test.catalog.by_user");
    assert_eq!(series.len(), MAX_SERIES_PER_METRIC);
    assert!(series.contains(&(vec!["u0".to_owned()], Number::Integer(2))));
    assert_eq!(values_of(&catalog, "eggmail.exporter.dropped_series"), [(Vec::new(), Number::Integer(10))]);
}

#[test]
fn large_counts_stop_at_the_largest_number_that_can_be_exported() {
    let numbers = [single(u64::MAX), single(usize::MAX), single(i64::MAX)];
    assert!(numbers.iter().all(|series| series[0].value == Number::Integer(i64::MAX)));
}

fn write_process_files(directory: &Path) {
    let status = "Name:\tmta\nThreads:\t17\nVmRSS:\t   2048 kB\nVmSwap:\t 0 kB\n";
    let stat = "42 (mta (odd) name) S 1 42 42 0 -1 4194560 1 2 3 4 250 75 0 0 20 0 17 0 100 1 1";
    fs::write(directory.join("status"), status).expect("written");
    fs::write(directory.join("stat"), stat).expect("written");
    fs::create_dir(directory.join("fd")).expect("created");
    for descriptor in 0..4 {
        fs::write(directory.join("fd").join(descriptor.to_string()), "").expect("written");
    }
}

#[test]
fn the_process_is_measured_from_the_files_the_kernel_offers() {
    let directory = tempfile::tempdir().expect("a directory");
    let catalog = MetricCatalog::default().with_observed(process_metrics::of_process_in(directory.path()));
    assert!(names_in(&catalog).is_empty());

    write_process_files(directory.path());
    let unlabeled = |value: i64| vec![(Vec::new(), Number::Integer(value))];
    assert_eq!(values_of(&catalog, "mta.process.open_fds"), unlabeled(3));
    assert_eq!(values_of(&catalog, "mta.process.threads"), unlabeled(17));
    assert_eq!(values_of(&catalog, "mta.process.memory.resident"), unlabeled(2048 * 1024));
    let expected = [("user", 2.5), ("system", 0.75)]
        .map(|(mode, seconds)| (vec![mode.to_owned()], Number::Decimal(seconds)));
    assert_eq!(values_of(&catalog, "mta.process.cpu.time"), expected);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_runtime_reports_its_threads_and_unfinished_tasks() {
    let idle = tokio::spawn(std::future::pending::<()>());
    let catalog = MetricCatalog::default().with_observed(runtime_metrics::of_runtime(&Handle::current()));
    assert_eq!(values_of(&catalog, "mta.runtime.workers"), [(Vec::new(), Number::Integer(2))]);
    let tasks = values_of(&catalog, "mta.runtime.tasks");
    assert!(matches!(tasks[0].1, Number::Integer(count) if count >= 1), "{tasks:?}");
    assert_eq!(values_of(&catalog, "mta.runtime.tasks.waiting").len(), 1);
    idle.abort();
}
