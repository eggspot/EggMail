use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::load::Run;
use crate::load::options::Encryption;
use crate::load::tally::SortedLatencies;
use crate::machine::{Machine, cpu_milliseconds_per_thousand, rounded};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct LoadReport {
    pub label: String,
    pub config: ReportedOptions,
    pub machine: Machine,
    pub seconds: f64,
    pub accepted: u64,
    pub failed: u64,
    pub rejected: u64,
    pub connect_errors: u64,
    pub session_limit_closes: u64,
    pub messages_per_second: f64,
    pub megabytes_per_second: f64,
    pub latency_ms: LatencyMilliseconds,
    pub server_cpu_ms_per1000_messages: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "PascalCase")]
pub struct ReportedOptions {
    pub host: String,
    pub port: u16,
    pub connections: usize,
    pub size: usize,
    pub recipients: usize,
    pub pipelining: bool,
    pub start_tls: bool,
    pub implicit_tls: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct LatencyMilliseconds {
    pub p50: f64,
    pub p95: f64,
    pub p99: f64,
    pub max: f64,
}

impl LatencyMilliseconds {
    pub(crate) fn of(latencies: &SortedLatencies) -> Self {
        Self {
            p50: latencies.milliseconds_at(0.50),
            p95: latencies.milliseconds_at(0.95),
            p99: latencies.milliseconds_at(0.99),
            max: latencies.milliseconds_at(1.0),
        }
    }
}

impl LoadReport {
    pub(crate) fn of(run: &Run, elapsed: Duration, server_cpu: Option<Duration>) -> Self {
        let Run { options, tally, .. } = run;
        let seconds = elapsed.as_secs_f64();
        let accepted = tally.accepted();
        Self {
            label: options.label.clone(),
            config: ReportedOptions {
                host: options.host.clone(),
                port: options.port,
                connections: options.connections,
                size: options.sizes[0].bytes,
                recipients: options.recipients,
                pipelining: options.pipelining,
                start_tls: options.encryption == Encryption::StartTls,
                implicit_tls: options.encryption == Encryption::Implicit,
            },
            machine: Machine::this(),
            seconds: rounded(seconds, 3),
            accepted,
            failed: tally.failed(),
            rejected: tally.rejected(),
            connect_errors: tally.connection_errors(),
            session_limit_closes: tally.session_limit_closes(),
            messages_per_second: rounded(accepted as f64 / seconds, 1),
            megabytes_per_second: rounded(tally.accepted_bytes() as f64 / seconds / 1e6, 2),
            latency_ms: LatencyMilliseconds::of(&tally.all_latencies()),
            server_cpu_ms_per1000_messages: cpu_milliseconds_per_thousand(server_cpu, accepted),
        }
    }
}
