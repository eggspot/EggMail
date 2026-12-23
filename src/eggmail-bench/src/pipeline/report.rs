use eggmail_storage::options::StorageBackend;
use serde::Serialize;

use super::PipelineOptions;
use super::load_process::MeasuredLoad;
use super::meter::Used;
use crate::load::LatencyMilliseconds;
use crate::machine::{Machine, cpu_milliseconds_per_thousand, rounded};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct PipelineReport {
    pub label: String,
    pub backend: &'static str,
    pub sqlite_sync: Option<&'static str>,
    pub history: &'static str,
    pub messages: u64,
    pub recipients: usize,
    pub connections: usize,
    pub size_bytes: usize,
    pub machine: Machine,
    pub ingest: Ingest,
    pub end_to_end: Option<Delivery>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Ingest {
    pub accepted: u64,
    pub messages_per_second: f64,
    pub latency_ms: LatencyMilliseconds,
    pub server_allocated_bytes_per_message: Option<u64>,
    pub server_cpu_ms_per1000_messages: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct Delivery {
    pub delivered_recipients: u64,
    pub seconds: f64,
    pub recipients_per_second: f64,
    pub server_allocated_bytes_per_message: Option<u64>,
    pub server_cpu_ms_per1000_messages: Option<f64>,
}

impl PipelineReport {
    pub(super) fn new(options: &PipelineOptions, ingest: Ingest, end_to_end: Option<Delivery>) -> Self {
        let is_sqlite = options.backend == StorageBackend::Sqlite;
        Self {
            label: options.label.clone(),
            backend: if is_sqlite { "sqlite" } else { "postgres" },
            sqlite_sync: is_sqlite.then(|| options.sync_mode.name()),
            history: options.history.name(),
            messages: options.traffic.messages,
            recipients: options.traffic.recipients,
            connections: options.traffic.connections,
            size_bytes: options.traffic.size,
            machine: Machine::this(),
            ingest,
            end_to_end,
        }
    }
}

impl Ingest {
    pub(super) fn of(load: &MeasuredLoad, used: &Used) -> Self {
        Self {
            accepted: load.accepted,
            messages_per_second: load.messages_per_second,
            latency_ms: load.latency_ms,
            server_allocated_bytes_per_message: bytes_per_message(used, load.accepted),
            server_cpu_ms_per1000_messages: cpu_milliseconds_per_thousand(used.cpu, load.accepted),
        }
    }
}

impl Delivery {
    pub(super) fn of(delivered_recipients: u64, messages: u64, used: &Used) -> Self {
        let seconds = used.elapsed.as_secs_f64();
        Self {
            delivered_recipients,
            seconds: rounded(seconds, 2),
            recipients_per_second: rounded(delivered_recipients as f64 / seconds, 1),
            server_allocated_bytes_per_message: bytes_per_message(used, messages),
            server_cpu_ms_per1000_messages: cpu_milliseconds_per_thousand(used.cpu, messages),
        }
    }
}

fn bytes_per_message(used: &Used, messages: u64) -> Option<u64> {
    used.heap_bytes?.checked_div(messages)
}
