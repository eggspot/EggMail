use std::time::{Duration, Instant};

use crate::machine::cpu_time_of;
use crate::measure::{HeapCounter, HeapUse};

pub(super) struct Meter {
    heap: HeapCounter,
    started: Instant,
    heap_before: Option<HeapUse>,
    cpu_before: Option<Duration>,
}

pub(super) struct Used {
    pub(super) elapsed: Duration,
    pub(super) heap_bytes: Option<u64>,
    pub(super) cpu: Option<Duration>,
}

impl Meter {
    pub(super) fn start(heap: HeapCounter) -> Self {
        Self { heap, started: Instant::now(), heap_before: heap(), cpu_before: own_cpu_time() }
    }

    pub(super) fn used(&self) -> Used {
        Used {
            elapsed: self.started.elapsed(),
            heap_bytes: (self.heap)().zip(self.heap_before).map(|(now, before)| now.bytes - before.bytes),
            cpu: own_cpu_time().zip(self.cpu_before).map(|(now, before)| now.saturating_sub(before)),
        }
    }
}

fn own_cpu_time() -> Option<Duration> {
    cpu_time_of(std::process::id())
}
