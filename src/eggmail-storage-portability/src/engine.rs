mod detail;
mod export;
mod import;
mod pages;
mod preflight;
mod steps;
mod verify;

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError};

use eggmail_core::{AbortSignal, AbortSwitch, Clock, LogLevel, MtaLog, SecretProtector};
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::transfer::{StorageTransfer, TransferChunkRecord, TransferTable};
use eggmail_storage::{Part, Storage, StorageBackend};
use uuid::Uuid;

use crate::activation::SwitchActivator;
use crate::error::{ErrorKind, PortabilityError, Result};
use crate::host::SwitchHost;
use crate::requests::{ChunkLimits, Observer, Progress};

const LOG_SOURCE: &str = "switch";

#[derive(Clone)]
pub struct SwitchEndpoint {
    pub storage: Arc<Storage>,
    pub secrets: Arc<dyn SecretProtector>,
    pub keys_protected_at_rest: bool,
}

impl SwitchEndpoint {
    fn describe(&self) -> String {
        let options = self.storage.options();
        match options.backend {
            StorageBackend::Sqlite => format!("SQLite ({})", options.sqlite.data_directory.display()),
            StorageBackend::Postgres => "PostgreSQL".to_owned(),
        }
    }
}

pub struct EngineServices {
    pub host: Arc<dyn SwitchHost>,
    pub activator: Option<Arc<dyn SwitchActivator>>,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub chunk_limits: ChunkLimits,
}

pub struct SwitchEngine {
    source: Option<SwitchEndpoint>,
    target: Option<SwitchEndpoint>,
    services: EngineServices,
    operation: tokio::sync::Mutex<()>,
    stop: Mutex<Option<AbortSwitch>>,
}

impl SwitchEngine {
    pub fn new(source: Option<SwitchEndpoint>, target: Option<SwitchEndpoint>, services: EngineServices) -> Self {
        Self { source, target, services, operation: tokio::sync::Mutex::default(), stop: Mutex::default() }
    }

    pub fn cancel(&self) {
        if let Some(stop) = self.stop.lock().unwrap_or_else(PoisonError::into_inner).as_ref() {
            stop.abort();
        }
    }

    async fn run<T>(&self, name: &str, work: impl Future<Output = Result<T>>) -> Result<T> {
        let Ok(_running) = self.operation.try_lock() else {
            return Err(PortabilityError::refused(
                "Another switch operation is still running in this process; wait for it or cancel it first.",
            ));
        };
        let stop = AbortSwitch::default();
        let signal = stop.signal();
        *self.stop.lock().unwrap_or_else(PoisonError::into_inner) = Some(stop);
        self.log(LogLevel::Information, &format!("{name} started"));
        let result = signal.unless_requested(work).await.unwrap_or_else(|| Err(PortabilityError::cancelled()));
        match &result {
            Ok(_) => self.log(LogLevel::Information, &format!("{name} finished")),
            Err(error) if error.kind() == ErrorKind::Cancelled => {
                self.log(LogLevel::Warning, &format!("{name} was cancelled; run it again to resume"));
            }
            Err(_) => {}
        }

        result
    }

    fn stop_signal(&self) -> Option<AbortSignal> {
        self.stop.lock().unwrap_or_else(PoisonError::into_inner).as_ref().map(AbortSwitch::signal)
    }

    fn report(&self, observer: Observer<'_>, progress: Progress) -> Result<()> {
        observer(&progress);
        if self.stop_signal().is_some_and(|signal| signal.is_requested()) {
            return Err(PortabilityError::cancelled());
        }

        Ok(())
    }

    fn log(&self, level: LogLevel, message: &str) {
        self.services.log.write(level, LOG_SOURCE, message, None);
    }

    fn source(&self) -> Result<&SwitchEndpoint> {
        self.source.as_ref().ok_or_else(|| {
            PortabilityError::refused("This operation needs the source store, which is not configured.")
        })
    }

    fn target(&self) -> Result<&SwitchEndpoint> {
        self.target.as_ref().ok_or_else(|| {
            PortabilityError::refused(
                "This operation needs the target store, which is not configured (give --to and the target settings).",
            )
        })
    }

    fn state(&self, switch_id: Uuid, role: SwitchRole, stage: SwitchStage, detail: &detail::Detail) -> SwitchState {
        SwitchState { switch_id, role, stage, updated_at: self.services.clock.now(), detail: Some(detail.to_json()) }
    }

    fn changed(&self, state: SwitchState, stage: SwitchStage) -> SwitchState {
        SwitchState { stage, updated_at: self.services.clock.now(), ..state }
    }

    async fn require_state(
        &self,
        transfer: &StorageTransfer,
        role: SwitchRole,
        allowed: &[SwitchStage],
    ) -> Result<SwitchState> {
        let state = transfer.state().await?;
        if let Some(state) = &state
            && state.role == role
            && allowed.contains(&state.stage)
        {
            return Ok(state.clone());
        }

        let allowed: Vec<&str> = allowed.iter().map(|stage| stage.name()).collect();
        Err(PortabilityError::refused(format!(
            "The {} is {}; this step needs it to be {}.",
            role.name().to_lowercase(),
            stage_of(state.as_ref()),
            allowed.join(" or ")
        )))
    }
}

fn stage_of(state: Option<&SwitchState>) -> &'static str {
    state.map_or("not part of a switch", |state| state.stage.name())
}

fn unsigned(count: i64) -> u64 {
    u64::try_from(count).unwrap_or(0)
}

fn tables_without_history(transfer: &StorageTransfer) -> impl Iterator<Item = &'static TransferTable> {
    TransferTable::all().iter().filter(|table| !table.is_split_by_day() && transfer.has_part(table.part()))
}

async fn applied_chunks(
    transfer: &StorageTransfer,
    switch_id: Uuid,
) -> Result<BTreeMap<String, TransferChunkRecord>> {
    let mut applied = BTreeMap::new();
    for part in Part::ALL {
        let chunks = transfer.applied_chunks(switch_id, part).await?;
        applied.extend(chunks.into_iter().map(|chunk| (chunk.chunk_id.clone(), chunk)));
    }

    Ok(applied)
}
