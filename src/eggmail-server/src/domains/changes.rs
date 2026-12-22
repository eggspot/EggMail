use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default)]
pub struct DomainChanges(AtomicU64);

impl DomainChanges {
    pub fn note(&self) {
        self.0.fetch_add(1, Ordering::AcqRel);
    }

    pub fn version(&self) -> u64 {
        self.0.load(Ordering::Acquire)
    }
}
