use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::routing::get;
use eggmail_core::timestamps;
use eggmail_observability::HealthReport;
use eggmail_storage::Storage;
use serde::Serialize;

use super::certificates::{source_name, subject_of};
use super::storage_switch::refusal;
use crate::api::Api;
use crate::api::answers::{self, Answer, optional_time};
use crate::api::call::Call;
use crate::api::operations::{VERSION, WarningAnswer, backend_name, history_mode_name, warning_answers};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StatusAnswer {
    version: &'static str,
    backend: &'static str,
    history_mode: &'static str,
    uptime_seconds: i64,
    queue: QueueStatus,
    storage: StorageStatus,
    certificates: Vec<CertificateStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pressure: Option<Pressure>,
    switch: SwitchStatus,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct QueueStatus {
    depth: i64,
    deferred: i64,
    oldest_due_at: Option<String>,
}

#[derive(Serialize)]
struct StorageStatus {
    healthy: bool,
    detail: String,
    warnings: Vec<WarningAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CertificateStatus {
    subject: String,
    not_after: String,
    source: &'static str,
}

#[derive(Serialize)]
struct SwitchStatus {
    state: String,
}

#[derive(Serialize)]
#[serde(untagged)]
enum Pressure {
    Sqlite(WriterPressure),
    Postgres(PoolPressure),
}

#[derive(Serialize)]
struct WriterPressure {
    #[serde(rename = "writerQueueDepth")]
    depth: usize,
    #[serde(rename = "writerQueueOverThresholdSeconds")]
    over_threshold_seconds: u64,
    #[serde(rename = "commitP99Ms")]
    commit_p99_ms: f64,
    advisory: bool,
    #[serde(rename = "queueDepthThreshold")]
    depth_threshold: usize,
    #[serde(rename = "queueThresholdSeconds")]
    threshold_seconds: u64,
    #[serde(rename = "commitP99ThresholdMs")]
    commit_p99_threshold_ms: f64,
}

#[derive(Serialize)]
struct PoolPressure {
    advisory: bool,
    #[serde(rename = "poolPendingRequests")]
    pending_requests: usize,
    #[serde(rename = "poolConnectionsInUse")]
    connections_in_use: usize,
    #[serde(rename = "poolMaxSize")]
    max_size: usize,
    #[serde(rename = "poolWaitingPercent")]
    waiting_percent: f64,
    #[serde(rename = "poolSamples")]
    samples: usize,
    #[serde(rename = "poolTimeouts")]
    timeouts: u64,
    #[serde(rename = "poolWindowSeconds")]
    window_seconds: u64,
    #[serde(rename = "poolWaitingPercentThreshold")]
    waiting_percent_threshold: u32,
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new().route("/status", get(show))
}

async fn show(call: Call) -> Answer {
    call.admin().await?;
    let storage = &call.api.storage;
    let queue = storage.queue.statistics().await?;
    let health = call.api.health.report().await;
    let certificates = storage.config.certificates().await?;
    let switch = call.api.storage_switch.status().await.map_err(refusal)?;
    let active = certificates.iter().filter(|certificate| certificate.active);
    let options = storage.options();
    answers::ok(&StatusAnswer {
        version: VERSION,
        backend: backend_name(options.backend),
        history_mode: history_mode_name(options.history.mode),
        uptime_seconds: (call.api.clock.now() - call.api.started_at).whole_seconds(),
        queue: QueueStatus {
            depth: queue.queued + queue.leased + queue.deferred,
            deferred: queue.deferred,
            oldest_due_at: optional_time(queue.oldest_due_at),
        },
        storage: StorageStatus {
            healthy: health.is_ready,
            detail: storage_detail(&health),
            warnings: warning_answers(&health),
        },
        certificates: active
            .map(|certificate| CertificateStatus {
                subject: subject_of(certificate),
                not_after: timestamps::iso_milliseconds(certificate.not_after),
                source: source_name(&certificate.source),
            })
            .collect(),
        pressure: pressure_of(storage),
        switch: SwitchStatus { state: switch.state },
    })
}

fn storage_detail(health: &HealthReport) -> String {
    let backend = health.details.get("storage.backend");
    let subject = backend.map_or_else(|| "Storage".to_owned(), |backend| format!("{backend} storage"));
    format!("{subject} is {}.", if health.is_ready { "ready" } else { "not ready" })
}

fn pressure_of(storage: &Storage) -> Option<Pressure> {
    let options = storage.options();
    if let Some(pressure) = storage.sqlite_pressure() {
        return Some(Pressure::Sqlite(WriterPressure {
            depth: pressure.waiting_commands,
            over_threshold_seconds: pressure.queue_deep_for.as_secs(),
            commit_p99_ms: milliseconds(pressure.commit_p99),
            advisory: pressure.is_advisory,
            depth_threshold: options.sqlite.pressure_queue_depth,
            threshold_seconds: options.sqlite.pressure_queue_duration.as_secs(),
            commit_p99_threshold_ms: milliseconds(options.sqlite.pressure_commit_p99),
        }));
    }

    storage.postgres_pressure().map(|pressure| {
        Pressure::Postgres(PoolPressure {
            advisory: pressure.is_advisory,
            pending_requests: pressure.waiting_requests,
            connections_in_use: pressure.connections_in_use,
            max_size: pressure.max_pool_size,
            waiting_percent: pressure.waiting_percent,
            samples: pressure.samples,
            timeouts: pressure.timeouts,
            window_seconds: options.postgres.pressure_window.as_secs(),
            waiting_percent_threshold: options.postgres.pressure_waiting_percent,
        })
    })
}

fn milliseconds(duration: Duration) -> f64 {
    (duration.as_secs_f64() * 10_000.0).round() / 10.0
}
