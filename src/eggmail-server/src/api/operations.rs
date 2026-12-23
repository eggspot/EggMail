use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::State;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use eggmail_observability::{HealthReport, HealthWarning, prometheus};
use eggmail_storage::StorageBackend;
use eggmail_storage::options::HistoryMode;
use http::{HeaderValue, StatusCode, header};
use serde::Serialize;

use super::Api;
use super::answers::{self, Answer};
use super::call::Call;
use super::mail::imports::{self, ImportCapability};
use super::mail::linked_servers::{self, LinkedServerCapability};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
const RETRY_WHEN_NOT_READY: HeaderValue = HeaderValue::from_static("5");
const NO_STORE: HeaderValue = HeaderValue::from_static("no-store");

#[derive(Serialize)]
pub struct WarningAnswer {
    code: String,
    message: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CapabilitiesAnswer {
    version: &'static str,
    backend: &'static str,
    history: HistoryCapability,
    content: ContentCapability,
    limits: LimitsCapability,
    inbound: InboundCapability,
    external_sign_in: Option<ExternalSignInCapability>,
    mail_import: Option<ImportCapability>,
    ai_access: Option<AiAccessCapability>,
    linked_servers: Option<LinkedServerCapability>,
    warnings: Vec<WarningAnswer>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExternalSignInCapability {
    provider: String,
    display_name: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct AiAccessCapability {
    url: Option<String>,
    allows_registration: bool,
}

#[derive(Serialize)]
struct HistoryCapability {
    mode: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ContentCapability {
    retention_days: u32,
    store_attachments: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct LimitsCapability {
    max_message_bytes: u64,
    max_recipients: usize,
}

#[derive(Serialize)]
struct InboundCapability {
    enabled: bool,
}

#[derive(Serialize)]
struct LivenessAnswer {
    status: &'static str,
}

#[derive(Serialize)]
struct ReadinessAnswer {
    status: &'static str,
    warnings: Vec<WarningAnswer>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new().route("/healthz", get(liveness)).route("/readyz", get(readiness)).route("/metrics", get(metrics))
}

pub async fn capabilities(call: Call) -> Answer {
    let (settings, storage) = (call.api.settings(), call.api.storage.options());
    let content = &storage.content;
    let health = call.api.health.report().await;
    answers::ok(&CapabilitiesAnswer {
        version: VERSION,
        backend: backend_name(storage.backend),
        history: HistoryCapability { mode: history_mode_name(storage.history.mode) },
        content: ContentCapability {
            retention_days: content.retention_days,
            store_attachments: content.store_attachments && content.allow_attachment_storage,
        },
        limits: LimitsCapability {
            max_message_bytes: settings.smtp.max_message_size,
            max_recipients: settings.smtp.max_recipients,
        },
        inbound: InboundCapability { enabled: settings.inbound.enabled },
        external_sign_in: call.api.oidc.as_ref().map(|client| ExternalSignInCapability {
            provider: client.provider_name().to_owned(),
            display_name: client.display_name().to_owned(),
        }),
        mail_import: imports::capability(&call.api),
        ai_access: settings.mcp.enabled.then(|| AiAccessCapability {
            url: settings.mcp_url(),
            allows_registration: settings.mcp.allow_registration,
        }),
        linked_servers: linked_servers::capability(&call.api),
        warnings: warning_answers(&health),
    })
}

pub fn backend_name(backend: StorageBackend) -> &'static str {
    match backend {
        StorageBackend::Sqlite => "sqlite",
        StorageBackend::Postgres => "postgres",
    }
}

pub fn history_mode_name(mode: HistoryMode) -> &'static str {
    match mode {
        HistoryMode::Full => "full",
        HistoryMode::StatsOnly => "statsonly",
    }
}

pub fn warning_answers(health: &HealthReport) -> Vec<WarningAnswer> {
    let to_answer = |warning: &HealthWarning| WarningAnswer {
        code: warning.code.clone(),
        message: warning.message.clone(),
    };
    health.warnings.iter().map(to_answer).collect()
}

async fn liveness() -> Response {
    answers::json(StatusCode::OK, &LivenessAnswer { status: "ok" })
}

async fn readiness(State(api): State<Arc<Api>>) -> Response {
    let health = api.health.report().await;
    let (code, status) =
        if health.is_ready { (StatusCode::OK, "ready") } else { (StatusCode::SERVICE_UNAVAILABLE, "not_ready") };
    let answer = answers::json(code, &ReadinessAnswer { status, warnings: warning_answers(&health) });
    let mut response = with_no_store(answer);
    if !health.is_ready {
        response.headers_mut().insert(header::RETRY_AFTER, RETRY_WHEN_NOT_READY);
    }

    response
}

async fn metrics(call: Call) -> Response {
    with_no_store(match &call.api.metrics {
        None => StatusCode::NOT_FOUND.into_response(),
        Some(_) if !may_read_metrics(&call) => StatusCode::FORBIDDEN.into_response(),
        Some(metrics) => {
            let mut response = Response::new(Body::from(prometheus::render(&metrics.read())));
            let content_type = HeaderValue::from_static(prometheus::CONTENT_TYPE);
            response.headers_mut().insert(header::CONTENT_TYPE, content_type);
            response
        }
    })
}

fn with_no_store(mut response: Response) -> Response {
    response.headers_mut().insert(header::CACHE_CONTROL, NO_STORE);
    response
}

fn may_read_metrics(call: &Call) -> bool {
    call.client.is_direct_from(&call.api.limits().metrics_networks, call.headers())
}
