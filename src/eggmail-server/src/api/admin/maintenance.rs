use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use eggmail_storage::records::MaintenanceReport;
use serde::Serialize;

use crate::api::Api;
use crate::api::answers::{self, Answer, optional_time};
use crate::api::call::Call;

#[derive(Serialize)]
struct StartAnswer {
    status: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct StateAnswer {
    running: bool,
    started_at: Option<String>,
    finished_at: Option<String>,
    error: Option<&'static str>,
    reports: Vec<ReportAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ReportAnswer {
    job: &'static str,
    duration_ms: u128,
    rows_affected: u64,
    detail: Option<String>,
}

pub(crate) fn routes() -> Router<Arc<Api>> {
    Router::new().route("/maintenance", get(show)).route("/maintenance/run", post(start))
}

async fn start(call: Call) -> Answer {
    call.admin().await?;
    let status = if call.api.maintenance.start() { "started" } else { "running" };
    answers::accepted(&StartAnswer { status })
}

async fn show(call: Call) -> Answer {
    call.admin().await?;
    let state = call.api.maintenance.state();
    let report_answer = |report: MaintenanceReport| ReportAnswer {
        job: report.job,
        duration_ms: report.duration.as_millis(),
        rows_affected: report.rows,
        detail: report.detail,
    };
    answers::ok(&StateAnswer {
        running: state.is_running,
        started_at: optional_time(state.started_at),
        finished_at: optional_time(state.finished_at),
        error: state.problem,
        reports: state.reports.into_iter().map(report_answer).collect(),
    })
}
