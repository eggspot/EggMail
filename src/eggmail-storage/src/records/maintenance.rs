use std::collections::BTreeMap;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub struct MaintenanceReport {
    pub job: &'static str,
    pub duration: Duration,
    pub rows: u64,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StorageHealth {
    pub is_ready: bool,
    pub warnings: Vec<String>,
    pub details: BTreeMap<String, String>,
}
