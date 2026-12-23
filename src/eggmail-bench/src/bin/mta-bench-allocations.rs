use std::alloc::System;
use std::process::ExitCode;

use eggmail_bench::measure::HeapUse;
use eggmail_bench::program::run_bench;
use stats_alloc::{INSTRUMENTED_SYSTEM, StatsAlloc};

#[global_allocator]
static HEAP: &StatsAlloc<System> = &INSTRUMENTED_SYSTEM;

fn heap_use() -> Option<HeapUse> {
    let used = HEAP.stats();
    Some(HeapUse {
        bytes: used.bytes_allocated as u64,
        allocations: (used.allocations + used.reallocations) as u64,
    })
}

#[tokio::main]
async fn main() -> ExitCode {
    run_bench(std::env::args().skip(1).collect(), heap_use).await
}
