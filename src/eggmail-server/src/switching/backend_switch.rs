mod report;
mod session;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use eggmail_core::{BoxFuture, ids, timestamps};
use eggmail_storage::records::{SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::{StorageBackend, StorageEnvironment};
use eggmail_storage_portability::{
    BundleAccess, ChunkLimits, EngineServices, ErrorKind, PortabilityError, StartRequest, SwitchEndpoint, SwitchEngine,
    SwitchHost,
};
use tokio::task::JoinHandle;
use uuid::Uuid;

use self::report::{direction_of, other_backend, preflight_of, status_of_record};
use self::session::{Phase, Session};
use super::pointer::StoragePointer;
use super::store::SwitchStore;
use super::target;
use crate::error::ServerError;
use crate::settings::{LoadedSettings, Settings};
use crate::startup::data_directory::DataDirectoryLock;
use crate::storage_switch::{
    Preflight, StorageSwitch, SwitchError, SwitchRequest, SwitchResult, SwitchStatus, SwitchTarget,
};

pub struct BackendSwitchServices {
    pub source: SwitchEndpoint,
    pub settings: Arc<LoadedSettings>,
    pub bootstrap_file: PathBuf,
    pub host: Arc<dyn SwitchHost>,
    pub environment: StorageEnvironment,
}

pub struct BackendSwitch {
    services: BackendSwitchServices,
    job: tokio::sync::Mutex<Option<JoinHandle<()>>>,
    session: Mutex<Option<Arc<Session>>>,
}

struct OpenTarget {
    store: SwitchStore,
    engine: SwitchEngine,
    backend: StorageBackend,
    is_held_by_deployment: bool,
}

impl BackendSwitch {
    pub fn new(services: BackendSwitchServices) -> Self {
        Self { services, job: tokio::sync::Mutex::default(), session: Mutex::default() }
    }

    pub async fn stop(&self) {
        let mut job = self.job.lock().await;
        let Some(session) = self.session().filter(|session| session.phase() != Phase::RolledBack) else {
            return;
        };
        cancel(&session, job.take()).await;
        session.close_target().await;
    }

    fn settings(&self) -> &Settings {
        &self.services.settings.settings
    }

    fn backend(&self) -> StorageBackend {
        self.services.source.storage.options().backend
    }

    fn session(&self) -> Option<Arc<Session>> {
        self.session.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn unfinished_session(&self, step: &str) -> SwitchResult<Arc<Session>> {
        let session = self
            .session()
            .ok_or_else(|| wrong_state(format!("Cannot {step}: no backend switch is in progress on this instance.")))?;
        match session.phase() {
            Phase::RolledBack => Err(wrong_state(format!("Cannot {step}: the switch is rolled_back."))),
            _ => Ok(session),
        }
    }

    fn session_in(&self, expected: Phase, step: &str) -> SwitchResult<Arc<Session>> {
        let session = self.unfinished_session(step)?;
        let phase = session.phase();
        if phase.is_moving_data() {
            return Err(wrong_state(format!("Cannot {step}: the switch is still {}.", phase.name())));
        }

        if phase != expected {
            let (phase, expected) = (phase.name(), expected.name());
            return Err(wrong_state(format!("Cannot {step}: the switch is {phase}, not {expected}.")));
        }

        Ok(session)
    }

    fn engine(&self, source: SwitchEndpoint, target: SwitchEndpoint, pointer: StoragePointer) -> SwitchEngine {
        let StorageEnvironment { clock, log, .. } = self.services.environment.clone();
        let services = EngineServices {
            host: Arc::clone(&self.services.host),
            activator: Some(Arc::new(pointer)),
            clock,
            log,
            chunk_limits: ChunkLimits::default(),
        };
        SwitchEngine::new(Some(source), Some(target), services)
    }

    fn pointer(&self) -> StoragePointer {
        StoragePointer::new(self.services.settings.layers.clone(), self.services.bootstrap_file.clone())
    }

    async fn open_target(&self, target: &SwitchTarget) -> SwitchResult<OpenTarget> {
        let settings = target::settings_of_request(&self.services.settings.layers, target)?.settings;
        let store = self.open_store(&settings).await;
        let store =
            store.map_err(|error| SwitchError::NotReady(format!("The target storage cannot be opened: {error}")))?;
        let pointer = self.pointer();
        Ok(OpenTarget {
            backend: settings.storage.backend,
            is_held_by_deployment: pointer.is_held_by_deployment(&settings.storage),
            engine: self.engine(self.services.source.clone(), store.endpoint(), pointer),
            store,
        })
    }

    async fn open_store(&self, settings: &Settings) -> Result<SwitchStore, ServerError> {
        let lock = DataDirectoryLock::for_storage(&settings.storage)?;
        SwitchStore::open(settings, lock, self.services.environment.clone()).await
    }

    fn start_request(&self, switch_id: Uuid, request: &SwitchRequest, passphrase: Option<String>) -> StartRequest {
        StartRequest {
            switch_id: Some(switch_id),
            mode: request.mode,
            quiesce_timeout: self.settings().switch.quiesce_timeout,
            skips_history: !request.includes_history,
            bundle: Some(self.bundle_directory(switch_id)),
            passphrase,
            accepts_unprotected_target: !self.services.source.keys_protected_at_rest,
            ..StartRequest::default()
        }
    }

    fn bundle_directory(&self, switch_id: Uuid) -> PathBuf {
        let storage = self.services.source.storage.options();
        let directory = self.settings().switch.bundle_directory.clone().unwrap_or_else(|| {
            let parent = match storage.backend {
                StorageBackend::Sqlite => storage.sqlite.data_directory.clone(),
                StorageBackend::Postgres => std::env::temp_dir(),
            };
            parent.join("switch")
        });
        directory.join(ids::compact(switch_id))
    }

    async fn check_before_start(&self, request: SwitchRequest) -> SwitchResult<Preflight> {
        let target = self.open_target(&request.target).await?;
        let switch_id = ids::new_id_at(self.services.environment.clock.now());
        let report = target.engine.preflight(&self.start_request(switch_id, &request, None)).await;
        target.store.close().await;
        Ok(preflight_of(&report.map_err(refusal)?, target.is_held_by_deployment))
    }

    async fn start_now(&self, request: SwitchRequest, passphrase: String) -> SwitchResult<SwitchStatus> {
        let mut job = self.job.lock().await;
        if self.session().is_some_and(|session| session.phase() != Phase::RolledBack) {
            return Err(wrong_state("A backend switch is already in progress; finish or roll it back first."));
        }

        let target = self.open_target(&request.target).await?;
        let clock = Arc::clone(&self.services.environment.clock);
        let switch_id = ids::new_id_at(clock.now());
        let start = self.start_request(switch_id, &request, Some(passphrase.clone()));
        let problem = match target.engine.preflight(&start).await {
            Ok(report) if report.can_proceed() => None,
            Ok(report) => {
                let problems: Vec<&str> = report.errors().map(|check| check.message.as_str()).collect();
                let problem = format!("Preflight failed: {}", problems.join(" "));
                Some(SwitchError::Invalid { field: Some("target"), problem })
            }
            Err(error) => Some(refusal(error)),
        };
        if let Some(problem) = problem {
            target.store.close().await;
            return Err(problem);
        }

        let bundle = BundleAccess { directory: self.bundle_directory(switch_id), passphrase };
        let direction = direction_of(self.backend(), target.backend);
        let session = Arc::new(Session::new(switch_id, &request, direction, target, clock));
        *self.session.lock().unwrap_or_else(PoisonError::into_inner) = Some(Arc::clone(&session));
        let status = session.status();
        *job = Some(tokio::spawn(async move { session.run(start, bundle).await }));
        Ok(status)
    }

    async fn current_status(&self) -> SwitchResult<SwitchStatus> {
        if let Some(session) = self.session() {
            return Ok(session.status());
        }

        let state = self.stored_state().await?;
        let state = state.filter(|state| (state.role, state.stage) != (SwitchRole::Source, SwitchStage::Active));
        Ok(state.map_or_else(|| SwitchStatus::in_state("none"), |state| status_of_record(&state, self.backend())))
    }

    async fn stored_state(&self) -> SwitchResult<Option<SwitchState>> {
        self.services.source.storage.transfer.state().await.map_err(|error| SwitchError::Failed(error.into()))
    }

    async fn confirm_target(&self) -> SwitchResult<SwitchStatus> {
        let _step = self.job.lock().await;
        let session = self.session_in(Phase::Verified, "confirm")?;
        session.engine().confirm().await.map_err(refusal)?;
        session.enter(Phase::Confirmed);
        Ok(session.status())
    }

    async fn activate_target(&self) -> SwitchResult<SwitchStatus> {
        let _step = self.job.lock().await;
        let session = self.session_in(Phase::Confirmed, "activate")?;
        let activation = session.engine().activate().await.map_err(refusal)?;
        session.note_activation(activation);
        Ok(session.status())
    }

    async fn call_off(&self) -> SwitchResult<SwitchStatus> {
        let mut job = self.job.lock().await;
        if self.session().is_none() {
            return Err(wrong_state(
                "Cannot roll back: no backend switch is in progress on this instance. After a restart use 'mta \
                 migrate-storage rollback'.",
            ));
        }

        let session = self.unfinished_session("roll back")?;
        cancel(&session, job.take()).await;
        let has_begun = self.stored_state().await?.is_some_and(|state| {
            (state.switch_id, state.role) == (session.switch_id(), SwitchRole::Source)
                && state.stage != SwitchStage::Active
        });
        if has_begun {
            session.engine().roll_back(false).await.map_err(refusal)?;
        }

        session.enter(Phase::RolledBack);
        session.close_target().await;
        Ok(session.status())
    }

    async fn finalize_former_source(&self) -> SwitchResult<SwitchStatus> {
        let _step = self.job.lock().await;
        if let Some(session) = self.session().filter(|session| session.phase() != Phase::RolledBack) {
            return Err(wrong_state(format!(
                "Cannot finalize: the switch is {}; finalize is only possible once the application runs on the new \
                 backend and the target is active.",
                session.phase().name()
            )));
        }

        let is_active_target =
            |state: &SwitchState| (state.role, state.stage) == (SwitchRole::Target, SwitchStage::Active);
        if !self.stored_state().await?.as_ref().is_some_and(is_active_target) {
            return Err(wrong_state(
                "Cannot finalize: this instance is not running on the target of a completed switch.",
            ));
        }

        let former = other_backend(self.backend());
        let layers = &self.services.settings.layers;
        let settings = target::settings_of_former_source(layers, former).ok_or_else(|| {
            SwitchError::NotReady(
                "The former source is not described (SwitchSource:*). Finalize with 'mta migrate-storage finalize' \
                 instead."
                    .to_owned(),
            )
        })?;
        let unusable =
            |problem: String| SwitchError::NotReady(format!("The former source cannot be opened: {problem}"));
        if !settings.is_valid() {
            return Err(unusable(settings.problems.join(" ")));
        }

        let source = self.open_store(&settings.settings).await.map_err(|error| unusable(error.to_string()))?;
        let engine = self.engine(source.endpoint(), self.services.source.clone(), self.pointer());
        let finalized = engine.finalize(false, None).await;
        source.close().await;
        let now = self.services.environment.clock.now();
        Ok(SwitchStatus {
            switch_id: finalized.map_err(refusal)?.switch_id.map(ids::compact),
            updated_at: Some(timestamps::iso_milliseconds(now)),
            ..SwitchStatus::in_state("finalized")
        })
    }
}

impl StorageSwitch for BackendSwitch {
    fn preflight(&self, request: SwitchRequest) -> BoxFuture<'_, SwitchResult<Preflight>> {
        Box::pin(self.check_before_start(request))
    }

    fn start(&self, request: SwitchRequest, export_passphrase: String) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Box::pin(self.start_now(request, export_passphrase))
    }

    fn status(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Box::pin(self.current_status())
    }

    fn confirm(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Box::pin(self.confirm_target())
    }

    fn activate(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Box::pin(self.activate_target())
    }

    fn roll_back(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Box::pin(self.call_off())
    }

    fn finalize(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Box::pin(self.finalize_former_source())
    }
}

async fn cancel(session: &Session, job: Option<JoinHandle<()>>) {
    session.cancel();
    if let Some(job) = job {
        let _ = job.await;
    }
}

fn wrong_state(problem: impl Into<String>) -> SwitchError {
    SwitchError::WrongState(problem.into())
}

fn refusal(error: PortabilityError) -> SwitchError {
    match error.kind() {
        ErrorKind::Refused | ErrorKind::Cancelled => wrong_state(error.to_string()),
        ErrorKind::DamagedBundle | ErrorKind::Failed => SwitchError::Failed(ServerError::of(error)),
    }
}
