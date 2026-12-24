use std::sync::atomic::{AtomicU64, Ordering};

use eggmail_bench::measure::{Bench, HeapUse, without_heap_counter};
use eggmail_bench::steps::Group;
use serde_json::{Value, json};

static ALLOCATED: AtomicU64 = AtomicU64::new(0);

fn heap_use() -> Option<HeapUse> {
    let bytes = ALLOCATED.load(Ordering::Relaxed);
    Some(HeapUse { bytes, allocations: bytes / 50 })
}

fn saved(bench: &Bench) -> Value {
    let directory = tempfile::tempdir().expect("a temporary folder");
    let file = directory.path().join("steps.json");
    bench.save(&file).unwrap_or_else(|error| panic!("the result is saved: {error}"));
    serde_json::from_slice(&std::fs::read(file).expect("the result is there")).expect("JSON")
}

#[tokio::test]
async fn heap_use_is_reported_per_operation() {
    let mut bench = Bench::new(heap_use, None);
    bench.measure("one", async || ALLOCATED.fetch_add(100, Ordering::Relaxed)).await;
    bench.measure_batches("batch", 4, async || ALLOCATED.fetch_add(200, Ordering::Relaxed)).await;
    bench.measure_once("once", 10, async || _ = ALLOCATED.fetch_add(1000, Ordering::Relaxed)).await;
    let result = saved(&bench);
    assert_eq!(result["BytesPerOperation"], json!({ "one": 100, "batch": 50, "once": 100 }));
    assert_eq!(result["AllocationsPerOperation"], json!({ "one": 2, "batch": 1, "once": 2 }));
    assert!(result["NanosecondsPerOperation"]["one"].is_number());
}

#[tokio::test]
async fn only_the_wanted_steps_are_measured_and_time_needs_no_heap_counter() {
    let mut bench = Bench::new(without_heap_counter, Some("DKIM".to_owned()));
    let mut calls = 0;
    bench.measure("mime: parse", async || calls += 1).await;
    bench.measure("dkim: sign", async || ()).await;
    let result = saved(&bench);
    assert_eq!(calls, 0);
    assert_eq!(result["BytesPerOperation"], json!({}));
    let measured = result["NanosecondsPerOperation"].as_object().expect("the times");
    assert_eq!(measured.keys().collect::<Vec<_>>(), ["dkim: sign"]);
}

#[test]
fn every_group_of_steps_has_a_name() {
    for group in Group::ALL {
        assert_eq!(Group::parse(group.name()), Some(group));
    }

    assert_eq!(Group::parse("everything"), None);
}
