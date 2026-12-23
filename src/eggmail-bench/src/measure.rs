use std::collections::BTreeMap;
use std::hint::black_box;
use std::path::Path;
use std::time::{Duration, Instant};

use serde::Serialize;

use crate::Result;
use crate::machine::{Machine, rounded};

const PASSES: usize = 5;
const TIME_OF_A_PASS: Duration = Duration::from_millis(60);
const MOST_CALLS_IN_A_PASS: usize = 1 << 20;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct HeapUse {
    pub bytes: u64,
    pub allocations: u64,
}

pub type HeapCounter = fn() -> Option<HeapUse>;

pub fn without_heap_counter() -> Option<HeapUse> {
    None
}

pub struct Bench {
    heap: HeapCounter,
    only: Option<String>,
    steps: Vec<Step>,
}

#[derive(Debug, Clone, PartialEq)]
struct Step {
    name: String,
    nanoseconds: f64,
    heap: Option<HeapUse>,
}

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct StepsReport<'a> {
    kind: &'static str,
    machine: Machine,
    nanoseconds_per_operation: BTreeMap<&'a str, f64>,
    bytes_per_operation: BTreeMap<&'a str, u64>,
    allocations_per_operation: BTreeMap<&'a str, u64>,
}

#[derive(Clone, Copy)]
struct Pass {
    elapsed: Duration,
    heap: Option<HeapUse>,
}

impl Bench {
    pub fn new(heap: HeapCounter, only: Option<String>) -> Self {
        Self { heap, only: only.map(|only| only.to_lowercase()), steps: Vec::new() }
    }

    pub async fn measure<T>(&mut self, name: &str, work: impl AsyncFnMut() -> T) {
        self.measure_batches(name, 1, work).await;
    }

    pub async fn measure_batches<T>(
        &mut self,
        name: &str,
        operations: usize,
        mut work: impl AsyncFnMut() -> T,
    ) {
        if !self.is_wanted(name) {
            return;
        }

        let calls = calls_in_a_pass(&mut work).await;
        let mut passes = Vec::with_capacity(PASSES);
        for _ in 0..PASSES {
            passes.push(self.pass(&mut work, calls).await);
        }

        self.record(name, &passes, calls * operations);
    }

    pub async fn measure_once(&mut self, name: &str, operations: usize, work: impl AsyncFnOnce()) {
        let before = (self.heap)();
        let started = Instant::now();
        work().await;
        let elapsed = started.elapsed();
        let pass = Pass { elapsed, heap: used_since(before, (self.heap)()) };
        if self.is_wanted(name) {
            self.record(name, &[pass], operations);
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let of_heap = |read: fn(&HeapUse) -> u64| {
            let steps = self.steps.iter();
            steps.filter_map(|step| Some((step.name.as_str(), read(step.heap.as_ref()?)))).collect()
        };
        let report = StepsReport {
            kind: "steps",
            machine: Machine::this(),
            nanoseconds_per_operation: self
                .steps
                .iter()
                .map(|step| (step.name.as_str(), rounded(step.nanoseconds, 1)))
                .collect(),
            bytes_per_operation: of_heap(|heap| heap.bytes),
            allocations_per_operation: of_heap(|heap| heap.allocations),
        };
        Ok(std::fs::write(path, serde_json::to_vec_pretty(&report)?)?)
    }

    fn is_wanted(&self, name: &str) -> bool {
        self.only.as_ref().is_none_or(|only| name.to_lowercase().contains(only))
    }

    async fn pass<T>(&self, work: &mut impl AsyncFnMut() -> T, calls: usize) -> Pass {
        let before = (self.heap)();
        let started = Instant::now();
        for _ in 0..calls {
            black_box(work().await);
        }

        let elapsed = started.elapsed();
        Pass { elapsed, heap: used_since(before, (self.heap)()) }
    }

    fn record(&mut self, name: &str, passes: &[Pass], operations: usize) {
        let fastest = passes.iter().map(|pass| pass.elapsed).min().unwrap_or_default();
        let least_heap = passes.iter().filter_map(|pass| pass.heap).min_by_key(|heap| heap.bytes);
        let step = Step {
            name: name.to_owned(),
            nanoseconds: fastest.as_secs_f64() * 1e9 / operations as f64,
            heap: least_heap.map(|heap| HeapUse {
                bytes: per_operation(heap.bytes, operations),
                allocations: per_operation(heap.allocations, operations),
            }),
        };
        step.show();
        self.steps.push(step);
    }
}

impl Step {
    fn show(&self) {
        let Self { name, nanoseconds, heap } = self;
        let time = if *nanoseconds < 10_000.0 {
            format!("{nanoseconds:.1} ns")
        } else {
            format!("{:.1} us", nanoseconds / 1000.0)
        };
        let heap = heap.map(|heap| format!("{:>10} B {:>6} allocations", heap.bytes, heap.allocations));
        println!("{name:<72} {time:>14} {}", heap.unwrap_or_default());
    }
}

async fn calls_in_a_pass<T>(work: &mut impl AsyncFnMut() -> T) -> usize {
    let mut calls = 1;
    loop {
        let started = Instant::now();
        for _ in 0..calls {
            black_box(work().await);
        }

        if started.elapsed() >= TIME_OF_A_PASS || calls >= MOST_CALLS_IN_A_PASS {
            return calls;
        }

        calls *= 2;
    }
}

fn used_since(before: Option<HeapUse>, after: Option<HeapUse>) -> Option<HeapUse> {
    let (before, after) = before.zip(after)?;
    Some(HeapUse { bytes: after.bytes - before.bytes, allocations: after.allocations - before.allocations })
}

fn per_operation(total: u64, operations: usize) -> u64 {
    (total as f64 / operations as f64).round() as u64
}
