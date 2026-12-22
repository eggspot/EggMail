use eggmail_core::metrics::{COUNT_BOUNDS, Counter, Description, Distribution, Histogram, Instrument, Series};
use eggmail_observability::{MetricCatalog, MetricReading, Number, Readings, prometheus};

fn description(name: &'static str, unit: &'static str, labels: &'static [&'static str]) -> Description {
    Description { name, unit, help: "Some help", labels }
}

fn series<V>(label_values: &[&str], value: V) -> Series<V> {
    Series { label_values: label_values.iter().map(|value| (*value).to_owned()).collect(), value }
}

fn gauge(name: &'static str, unit: &'static str, value: Number) -> MetricReading {
    MetricReading { description: description(name, unit, &[]), readings: Readings::Gauge(vec![series(&[], value)]) }
}

#[test]
fn families_are_sorted_by_name_and_their_series_by_label() {
    let counter = MetricReading {
        description: description("mta.test.messages", "{message}", &["route", "listener"]),
        readings: Readings::Counter(vec![
            series(&["relay", "submission"], Number::Integer(2)),
            series(&["direct", "sub\"mis\\si\non"], Number::Integer(5)),
        ]),
    };
    let rendered = prometheus::render(&[counter, gauge("mta.test.active", "{session}", Number::Integer(3))]);
    let expected = concat!(
        "# HELP mta_test_active Some help\n",
        "# TYPE mta_test_active gauge\n",
        "mta_test_active 3\n",
        "# HELP mta_test_messages_total Some help\n",
        "# TYPE mta_test_messages_total counter\n",
        "mta_test_messages_total{listener=\"sub\\\"mis\\\\si\\non\",route=\"direct\"} 5\n",
        "mta_test_messages_total{listener=\"submission\",route=\"relay\"} 2\n",
    );
    assert_eq!(rendered, expected);
}

#[test]
fn names_carry_the_unit_and_the_kind_once() {
    let cases = [
        ("mta.test.a", "{x}", "mta_test_a_total"),
        ("mta.test.sent", "By", "mta_test_sent_bytes_total"),
        ("mta.test.time", "s", "mta_test_time_seconds_total"),
        ("mta.test.time_seconds", "s", "mta_test_time_seconds_total"),
        ("mta.test-b.total", "{x}", "mta_test_b_total"),
    ];
    for (name, unit, expected) in cases {
        let readings = Readings::Counter(vec![series(&[], Number::Integer(1))]);
        let rendered = prometheus::render(&[MetricReading { description: description(name, unit, &[]), readings }]);
        assert!(rendered.ends_with(&format!("\n{expected} 1\n")), "{rendered}");
    }

    let rendered = prometheus::render(&[gauge("mta.test.size", "By", Number::Integer(1))]);
    assert!(rendered.ends_with("\nmta_test_size_bytes 1\n"), "{rendered}");
}

#[test]
fn numbers_are_written_in_full() {
    let cases = [
        (Number::Integer(-4), "-4"),
        (Number::Decimal(0.0025), "0.0025"),
        (Number::Decimal(5.0), "5"),
        (Number::Decimal(f64::INFINITY), "+Inf"),
        (Number::Decimal(f64::NEG_INFINITY), "-Inf"),
        (Number::Decimal(f64::NAN), "NaN"),
    ];
    for (number, expected) in cases {
        let rendered = prometheus::render(&[gauge("mta.test.number", "{x}", number)]);
        assert!(rendered.ends_with(&format!("mta_test_number {expected}\n")), "{rendered}");
    }
}

#[test]
fn a_histogram_has_cumulative_buckets_a_sum_and_a_count() {
    let mut counts = vec![0; COUNT_BOUNDS.len() + 1];
    (counts[0], counts[5], counts[9], counts[12]) = (1, 1, 1, 2);
    let distribution = Distribution { bounds: &COUNT_BOUNDS, counts, sum: 20_741.5 };
    let reading = MetricReading {
        description: description("mta.test.batch.size", "{command}", &["file"]),
        readings: Readings::Histogram(vec![series(&["queue"], distribution)]),
    };
    let rendered = prometheus::render(&[reading]);
    assert!(rendered.contains("# TYPE mta_test_batch_size histogram\n"));
    for (bound, total) in [("1", 1), ("25", 1), ("50", 2), ("500", 2), ("1000", 3), ("5000", 3), ("+Inf", 5)] {
        let bucket = format!("mta_test_batch_size_bucket{{file=\"queue\",le=\"{bound}\"}} {total}\n");
        assert!(rendered.contains(&bucket), "{bucket}{rendered}");
    }

    assert!(rendered.contains("mta_test_batch_size_sum{file=\"queue\"} 20741.5\n"));
    assert!(rendered.ends_with("mta_test_batch_size_count{file=\"queue\"} 5\n"));
}

#[test]
fn updates_from_many_threads_are_all_counted() {
    static HITS: Counter = Counter::labeled("mta.test.prometheus.hits", "{hit}", "Hits", &["kind"]);
    static LATENCY: Histogram = Histogram::of_seconds("mta.test.prometheus.latency", "Latency", &[]);
    std::thread::scope(|threads| {
        for _ in 0..8 {
            threads.spawn(|| {
                for _ in 0..5_000 {
                    HITS.add_for(&["a"], 1);
                    LATENCY.record(0.003);
                }
            });
        }
    });
    let instruments = [Instrument::Counter(&HITS), Instrument::Histogram(&LATENCY)];
    let rendered = prometheus::render(&MetricCatalog::default().with_instruments(&instruments).read());
    for line in [
        "mta_test_prometheus_hits_total{kind=\"a\"} 40000\n",
        "mta_test_prometheus_latency_seconds_bucket{le=\"0.0025\"} 0\n",
        "mta_test_prometheus_latency_seconds_bucket{le=\"0.005\"} 40000\n",
        "mta_test_prometheus_latency_seconds_count 40000\n",
    ] {
        assert!(rendered.contains(line), "{line}{rendered}");
    }
}
