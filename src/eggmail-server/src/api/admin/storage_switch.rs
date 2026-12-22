use std::sync::Arc;

use axum::Router;
use axum::routing::{get, post};
use eggmail_storage::StorageBackend;
use serde::Deserialize;

use crate::api::Api;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::{ApiError, FieldErrors};
use crate::api::operations::backend_name;
use crate::api::text::{is_blank, is_longer_than};
use crate::storage_switch::{SwitchError, SwitchMode, SwitchRequest, SwitchTarget};

const SHORTEST_PASSPHRASE: usize = 12;
const QUEUE: &str = "queue";
const HISTORY: &str = "history";

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SwitchBody {
    to: Option<String>,
    target: Option<TargetBody>,
    include: Option<Vec<String>>,
    mode: Option<String>,
    export_passphrase: Option<String>,
    confirmation: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct TargetBody {
    connection_name: Option<String>,
    host: Option<String>,
    port: Option<u16>,
    database: Option<String>,
    path: Option<String>,
}

pub fn routes() -> Router<Arc<Api>> {
    Router::new()
        .route("/storage/switch", get(show))
        .route("/storage/switch/preflight", post(preflight))
        .route("/storage/switch/start", post(start))
        .route("/storage/switch/confirm", post(confirm))
        .route("/storage/switch/activate", post(activate))
        .route("/storage/switch/rollback", post(roll_back))
        .route("/storage/switch/finalize", post(finalize))
}

async fn show(call: Call) -> Answer {
    call.admin().await?;
    answers::ok(&call.api.storage_switch.status().await.map_err(refusal)?)
}

async fn preflight(call: Call) -> Answer {
    call.admin().await?;
    let mut errors = FieldErrors::default();
    let request = call.read::<SwitchBody>().await?.request(call.api.storage.options().backend, &mut errors);
    let request = checked(request, errors)?;
    answers::ok(&call.api.storage_switch.preflight(request).await.map_err(refusal)?)
}

async fn start(call: Call) -> Answer {
    call.admin().await?;
    let mut errors = FieldErrors::default();
    let mut body = call.read::<SwitchBody>().await?;
    let passphrase = body.export_passphrase.take().unwrap_or_default();
    if !is_longer_than(&passphrase, SHORTEST_PASSPHRASE - 1) {
        errors.add("exportPassphrase", format!("At least {SHORTEST_PASSPHRASE} characters."));
    }

    let phrase = format!("switch to {}", body.to.as_deref().unwrap_or_default());
    if body.confirmation.as_ref() != Some(&phrase) {
        errors.add("confirmation", format!("Type \"{phrase}\" to confirm."));
    }

    let request = checked(body.request(call.api.storage.options().backend, &mut errors), errors)?;
    answers::accepted(&call.api.storage_switch.start(request, passphrase).await.map_err(refusal)?)
}

async fn confirm(call: Call) -> Answer {
    call.admin().await?;
    answers::ok(&call.api.storage_switch.confirm().await.map_err(refusal)?)
}

async fn activate(call: Call) -> Answer {
    call.admin().await?;
    answers::ok(&call.api.storage_switch.activate().await.map_err(refusal)?)
}

async fn roll_back(call: Call) -> Answer {
    call.admin().await?;
    answers::ok(&call.api.storage_switch.roll_back().await.map_err(refusal)?)
}

async fn finalize(call: Call) -> Answer {
    call.admin().await?;
    answers::ok(&call.api.storage_switch.finalize().await.map_err(refusal)?)
}

fn checked(request: Option<SwitchRequest>, errors: FieldErrors) -> Result<SwitchRequest, ApiError> {
    errors.check()?;
    request.ok_or_else(|| ApiError::invalid("target", "Required."))
}

pub fn refusal(error: SwitchError) -> ApiError {
    match error {
        SwitchError::NotReady(detail) => ApiError::not_ready(detail),
        SwitchError::WrongState(detail) => ApiError::conflict(detail),
        SwitchError::Invalid { field, problem } => ApiError::invalid(field.unwrap_or("$"), problem),
        SwitchError::Failed(error) => error.into(),
    }
}

impl SwitchBody {
    fn request(self, current: StorageBackend, errors: &mut FieldErrors) -> Option<SwitchRequest> {
        let backend = match self.to.as_deref() {
            Some("postgres") => Some(StorageBackend::Postgres),
            Some("sqlite") => Some(StorageBackend::Sqlite),
            _ => None,
        };
        if backend.is_none() {
            errors.add("to", "Must be \"postgres\" or \"sqlite\".");
        } else if backend == Some(current) {
            errors.add("to", format!("The server already uses {}.", backend_name(current)));
        }

        let mode = self.mode.as_deref().and_then(SwitchMode::of_name);
        if mode.is_none() {
            errors.add("mode", "Must be \"drain\" or \"quiesce\".");
        }

        let includes = |part: &str| self.include.iter().flatten().any(|name| name == part);
        let (includes_queue, includes_history) = (includes(QUEUE), includes(HISTORY));
        let is_known = |name: &String| name == QUEUE || name == HISTORY;
        if !self.include.as_ref().is_some_and(|names| names.iter().all(is_known)) {
            errors.add("include", "Must be a list of \"queue\" and/or \"history\".");
        } else if mode == Some(SwitchMode::Drain) && includes_queue {
            let problem = "Queued mail only moves with mode \"quiesce\"; a drain empties the queue first.";
            errors.add("include", problem);
        }

        let target = match self.target {
            Some(target) => target.target(backend?, errors),
            None => {
                errors.add("target", "Required.");
                None
            }
        };
        Some(SwitchRequest { target: target?, mode: mode?, includes_queue, includes_history })
    }
}

impl TargetBody {
    fn target(self, backend: StorageBackend, errors: &mut FieldErrors) -> Option<SwitchTarget> {
        let given = |text: Option<String>| text.filter(|text| !is_blank(Some(text)));
        let target = match backend {
            StorageBackend::Sqlite => given(self.path).map(|directory| SwitchTarget::Sqlite { directory }),
            StorageBackend::Postgres => match (given(self.connection_name), given(self.host), given(self.database)) {
                (Some(name), ..) => Some(SwitchTarget::PostgresConnection { name }),
                (None, Some(host), Some(database)) => {
                    Some(SwitchTarget::Postgres { host, port: self.port, database })
                }
                _ => None,
            },
        };
        if target.is_none() {
            match backend {
                StorageBackend::Sqlite => errors.add("target.path", "Required."),
                StorageBackend::Postgres => errors.add("target", "Give a connection name, or host and database."),
            }
        }

        target
    }
}
