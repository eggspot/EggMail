use std::collections::BTreeSet;
use std::error::Error;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::{BoxFuture, Clock as _, SecretError, SecretProtector, SecretPurpose};
use eggmail_storage::options::{HistoryMode, SqliteSyncMode};
use eggmail_storage::records::{DeliveryAttempt, DeliveryOutcome, SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::transfer::{TransferRow, TransferTable};
use eggmail_storage::{Part, Storage, StorageBackend, StorageEnvironment, StorageOptions};
use eggmail_storage_portability::{
    Activation, ActivationRequest, BundleAccess, ChunkLimits, EngineServices, ErrorKind, ExportSummary, ImportOptions,
    ImportScope, ImportSummary, PortabilityError, Progress, StartRequest, SwitchActivator, SwitchEndpoint,
    SwitchEngine, SwitchHost, SwitchMode, VerifyReport,
};
use eggmail_testkit::{ManualClock, PostgresDatabase, RecordedLog, accelerated};
use tempfile::TempDir;
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

pub(crate) const START: OffsetDateTime = datetime!(2026-10-12 12:30 UTC);
pub(crate) const MINUTE: Duration = Duration::from_secs(60);
pub(crate) const DAY: Duration = Duration::from_secs(24 * 60 * 60);
pub(crate) const PASSPHRASE: &str = "correct horse battery staple";

const TEST_TIMEOUT: Duration = Duration::from_secs(180);
const SMALL_CHUNKS: ChunkLimits = ChunkLimits { rows: 7, bytes: 32 * 1024 * 1024 };

macro_rules! between_stores {
    ($(async fn $name:ident($pair:ident) $body:block)+) => {
        $(mod $name {
            use super::*;

            async fn scenario($pair: $crate::rig::Pair) $body

            #[test]
            fn sqlite_to_sqlite() {
                $crate::rig::run($crate::rig::Place::Sqlite, $crate::rig::Place::Sqlite, scenario);
            }

            #[test]
            fn sqlite_to_postgres() {
                $crate::rig::run($crate::rig::Place::Sqlite, $crate::rig::Place::Postgres, scenario);
            }

            #[test]
            fn postgres_to_sqlite() {
                $crate::rig::run($crate::rig::Place::Postgres, $crate::rig::Place::Sqlite, scenario);
            }
        })+
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Place {
    Sqlite,
    Postgres,
}

pub(crate) fn run<F: Future<Output = ()>>(from: Place, to: Place, scenario: impl FnOnce(Pair) -> F) {
    let folder = TempDir::new().expect("a temporary folder");
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .expect("a runtime starts");
    runtime.block_on(async {
        let database = if [from, to].contains(&Place::Postgres) {
            match PostgresDatabase::create().await {
                Some(database) => Some(database),
                None => return,
            }
        } else {
            None
        };
        let pair = Pair::open(from, to, database.as_ref(), folder.path()).await;
        let (source, target) = (Arc::clone(&pair.source.storage), Arc::clone(&pair.target.storage));
        let time_limit = TEST_TIMEOUT * u32::try_from(accelerated::scaled(1)).unwrap_or(u32::MAX);
        tokio::time::timeout(time_limit, scenario(pair)).await.expect("the test finishes in time");
        source.close().await;
        target.close().await;
        drop((source, target));
        if let Some(database) = database {
            database.remove().await;
        }
    });
}

pub(crate) struct Ring(u8);

impl SecretProtector for Ring {
    fn protect(&self, plaintext: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        let mut protected = vec![self.0];
        protected.extend_from_slice(purpose.name().as_bytes());
        protected.extend(plaintext.iter().map(|byte| byte ^ self.0));
        Ok(protected)
    }

    fn unprotect(&self, protected: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        let rest = protected.strip_prefix(&[self.0]).ok_or(SecretError::UnknownKey)?;
        let hidden = rest.strip_prefix(purpose.name().as_bytes()).ok_or(SecretError::Damaged)?;
        Ok(hidden.iter().map(|byte| byte ^ self.0).collect())
    }
}

pub(crate) struct Store {
    pub(crate) storage: Arc<Storage>,
    pub(crate) ring: Arc<Ring>,
    pub(crate) keys_protected_at_rest: bool,
    environment: StorageEnvironment,
}

impl Store {
    async fn open(options: StorageOptions, ring: u8, environment: StorageEnvironment) -> Self {
        let storage = Storage::open(options, environment.clone()).await.expect("the store opens");
        Self { storage: Arc::new(storage), ring: Arc::new(Ring(ring)), keys_protected_at_rest: true, environment }
    }

    async fn reopen_with(&mut self, change: impl FnOnce(&mut StorageOptions)) {
        let mut options = self.storage.options().clone();
        change(&mut options);
        self.storage.close().await;
        let storage = Storage::open(options, self.environment.clone()).await.expect("the store opens again");
        self.storage = Arc::new(storage);
    }

    pub(crate) fn endpoint(&self) -> SwitchEndpoint {
        SwitchEndpoint {
            storage: Arc::clone(&self.storage),
            secrets: Arc::clone(&self.ring) as _,
            keys_protected_at_rest: self.keys_protected_at_rest,
        }
    }

    pub(crate) fn protect(&self, secret: &str, purpose: SecretPurpose) -> Vec<u8> {
        self.ring.protect(secret.as_bytes(), purpose).expect("the secret is protected")
    }

    pub(crate) fn tables(&self) -> impl Iterator<Item = &'static TransferTable> {
        TransferTable::all().iter().filter(|table| self.storage.transfer.has_part(table.part()))
    }

    pub(crate) async fn rows(&self, table: &'static TransferTable) -> Vec<TransferRow> {
        let mut rows: Vec<TransferRow> = Vec::new();
        loop {
            let page = self.storage.transfer.read_page(table, None, rows.last()).await.expect("the table is readable");
            if page.is_empty() {
                return rows;
            }

            rows.extend(page);
        }
    }

    pub(crate) async fn content_of(&self, name: &str) -> BTreeSet<String> {
        let table = table(name);
        let rows = self.rows(table).await;
        rows.iter().map(|row| table.canonical(row).expect("the row is written")).collect()
    }

    pub(crate) async fn count(&self, name: &str) -> usize {
        let count = self.storage.transfer.count(table(name), None).await.expect("the rows are counted");
        usize::try_from(count).expect("a count is not negative")
    }

    pub(crate) async fn secrets(&self) -> BTreeSet<(&'static str, String, String)> {
        let mut secrets = BTreeSet::new();
        for table in self.tables() {
            let Some(purpose) = table.secret_purpose() else {
                continue;
            };
            for row in self.rows(table).await {
                let Some(secret) = table.secret(&row) else {
                    continue;
                };
                let secret = self.ring.unprotect(secret, purpose).expect("the store's own ring opens it");
                let secret = String::from_utf8(secret).expect("the seeded secrets are text");
                secrets.insert((table.name(), table.canonical(&row).expect("the row is written"), secret));
            }
        }

        secrets
    }

    pub(crate) async fn is_empty(&self) -> bool {
        self.storage.transfer.non_empty_tables().await.expect("the tables are readable").is_empty()
    }

    pub(crate) async fn stage(&self) -> Option<SwitchStage> {
        self.storage.transfer.state().await.expect("the state is readable").map(|state| state.stage)
    }

    pub(crate) async fn activate(&self) {
        let activated = self.storage.transfer.activate_confirmed_target(START).await.expect("the target is activated");
        assert_eq!(activated.map(|state| state.stage), Some(SwitchStage::Active));
    }

    pub(crate) async fn claim(&self) -> Vec<Uuid> {
        let claimed = self.storage.queue.claim("worker", 100, START + 3 * DAY, MINUTE).await;
        claimed.expect("the queue is readable").into_iter().map(|delivery| delivery.delivery_id).collect()
    }

    pub(crate) async fn deliver_everything(&self) {
        for delivery_id in self.claim().await {
            let attempt = DeliveryAttempt::new(delivery_id, DeliveryOutcome::Delivered, START);
            self.storage.queue.record_attempt(attempt).await.expect("the attempt is recorded");
        }
    }
}

pub(crate) struct Pair {
    pub(crate) source: Store,
    pub(crate) target: Store,
    pub(crate) host: Arc<RecordingHost>,
    pub(crate) activator: Arc<RecordingActivator>,
    pub(crate) log: Arc<RecordedLog>,
    clock: Arc<ManualClock>,
    folder: PathBuf,
}

impl Pair {
    async fn open(from: Place, to: Place, database: Option<&PostgresDatabase>, folder: &Path) -> Self {
        let clock = Arc::new(ManualClock::starting_at(START));
        let log = Arc::new(RecordedLog::default());
        let environment = StorageEnvironment {
            clock: Arc::clone(&clock) as _,
            log: Arc::clone(&log) as _,
            ..StorageEnvironment::default()
        };
        let options = |place, name: &str| {
            let mut options = StorageOptions::default();
            options.history.mode = HistoryMode::Full;
            options.sqlite.data_directory = folder.join(name);
            options.sqlite.sync_mode = SqliteSyncMode::Off;
            options.sqlite.config_sync_mode = SqliteSyncMode::Off;
            options.sqlite.stats_flush_interval = Duration::ZERO;
            options.postgres.stats_flush_interval = Duration::ZERO;
            options.postgres.partitions_ahead_days = 1;
            options.postgres.max_pool_size = 8;
            if place == Place::Postgres {
                options.backend = StorageBackend::Postgres;
                options.postgres.owner_connection_string = database.map(PostgresDatabase::connection_string);
            }

            options
        };
        Self {
            source: Store::open(options(from, "source"), 0x5a, environment.clone()).await,
            target: Store::open(options(to, "target"), 0xa5, environment).await,
            host: Arc::default(),
            activator: Arc::default(),
            log,
            clock,
            folder: folder.to_path_buf(),
        }
    }

    pub(crate) async fn reopen_source_with(mut self, change: impl FnOnce(&mut StorageOptions)) -> Self {
        self.source.reopen_with(change).await;
        self
    }

    pub(crate) async fn reopen_target_with(mut self, change: impl FnOnce(&mut StorageOptions)) -> Self {
        self.target.reopen_with(change).await;
        self
    }

    pub(crate) fn with_unprotected_target(mut self) -> Self {
        self.target.keys_protected_at_rest = false;
        self
    }

    pub(crate) async fn another_store(&self, name: &str) -> Store {
        let mut options = StorageOptions::default();
        options.sqlite.data_directory = self.folder.join(name);
        options.sqlite.sync_mode = SqliteSyncMode::Off;
        options.sqlite.config_sync_mode = SqliteSyncMode::Off;
        Store::open(options, 0x33, self.source.environment.clone()).await
    }

    pub(crate) fn bundle(&self) -> BundleAccess {
        self.bundle_named("bundle")
    }

    pub(crate) fn bundle_named(&self, name: &str) -> BundleAccess {
        BundleAccess { directory: self.folder.join(name), passphrase: PASSPHRASE.to_owned() }
    }

    pub(crate) fn engine(&self) -> SwitchEngine {
        self.engine_between(Some(&self.source), Some(&self.target))
    }

    pub(crate) fn engine_between(&self, source: Option<&Store>, target: Option<&Store>) -> SwitchEngine {
        self.engine_with(source.map(Store::endpoint), target.map(Store::endpoint))
    }

    pub(crate) fn engine_with(&self, source: Option<SwitchEndpoint>, target: Option<SwitchEndpoint>) -> SwitchEngine {
        let services = EngineServices {
            host: Arc::clone(&self.host) as _,
            activator: Some(Arc::clone(&self.activator) as _),
            clock: Arc::clone(&self.clock) as _,
            log: Arc::clone(&self.log) as _,
            chunk_limits: SMALL_CHUNKS,
        };
        SwitchEngine::new(source, target, services)
    }

    pub(crate) fn request(&self, mode: SwitchMode) -> StartRequest {
        let BundleAccess { directory, passphrase } = self.bundle();
        StartRequest { mode, bundle: Some(directory), passphrase: Some(passphrase), ..StartRequest::default() }
    }

    pub(crate) async fn quiesce(&self, engine: &SwitchEngine) {
        self.quiesce_into(engine, "bundle").await;
    }

    pub(crate) async fn quiesce_into(&self, engine: &SwitchEngine, bundle: &str) {
        let bundle = Some(self.bundle_named(bundle).directory);
        let request = StartRequest { bundle, ..self.request(SwitchMode::Quiesce) };
        engine.start(&request, &unobserved).await.expect("the switch starts");
    }

    pub(crate) async fn export(&self, engine: &SwitchEngine) -> ExportSummary {
        engine.export(&self.bundle(), false, &unobserved).await.expect("the bundle is exported")
    }

    pub(crate) async fn exported(&self) -> SwitchEngine {
        let engine = self.engine();
        self.quiesce(&engine).await;
        self.export(&engine).await;
        engine
    }

    pub(crate) async fn try_import(
        &self,
        engine: &SwitchEngine,
        scope: ImportScope,
    ) -> Result<ImportSummary, PortabilityError> {
        engine.import(&self.bundle(), importing(scope), &unobserved).await
    }

    pub(crate) async fn import(&self, engine: &SwitchEngine, scope: ImportScope) -> ImportSummary {
        self.try_import(engine, scope).await.expect("the bundle is imported")
    }

    pub(crate) async fn verify(&self, engine: &SwitchEngine) -> VerifyReport {
        engine.verify(&self.bundle(), &unobserved).await.expect("the verification runs")
    }

    pub(crate) async fn verified(&self, engine: &SwitchEngine) -> VerifyReport {
        let report = self.verify(engine).await;
        assert!(report.is_ok(), "{:?}", report.problems);
        report
    }

    pub(crate) async fn confirmed(&self, engine: &SwitchEngine) -> ExportSummary {
        self.quiesce(engine).await;
        let exported = self.export(engine).await;
        self.import(engine, ImportScope::All).await;
        self.verified(engine).await;
        engine.confirm().await.expect("the target is confirmed");
        exported
    }

    pub(crate) async fn assert_same_content(&self, includes_history: bool) {
        assert_same_content(&self.source, &self.target, includes_history).await;
    }
}

pub(crate) async fn assert_same_content(source: &Store, target: &Store, includes_history: bool) {
    for table in source.tables().filter(|table| includes_history || table.part() != Part::History) {
        let (before, after) = (source.content_of(table.name()).await, target.content_of(table.name()).await);
        assert_eq!(before, after, "{}", table.name());
    }

    let secrets = source.secrets().await;
    assert!(!secrets.is_empty());
    assert_eq!(secrets, target.secrets().await);
}

pub(crate) fn importing(scope: ImportScope) -> ImportOptions {
    ImportOptions { scope, ..ImportOptions::default() }
}

pub(crate) fn unobserved(_progress: &Progress) {}

pub(crate) fn table(name: &str) -> &'static TransferTable {
    TransferTable::named(name).unwrap_or_else(|| panic!("{name} is not transferred"))
}

pub(crate) fn state(role: SwitchRole, stage: SwitchStage) -> SwitchState {
    SwitchState { switch_id: Uuid::from_u128(0xaa), role, stage, updated_at: START, detail: None }
}

#[track_caller]
pub(crate) fn assert_fails<T>(result: Result<T, PortabilityError>, kind: ErrorKind, part: &str) {
    let error = result.err().expect("the step is refused");
    assert_eq!(error.kind(), kind, "{error}");
    assert!(error.to_string().contains(part), "'{error}' does not contain '{part}'");
}

#[derive(Default)]
pub(crate) struct RecordingHost {
    stopped_accepting: AtomicBool,
    paused_dispatch: AtomicBool,
    fails: AtomicBool,
    waited: Mutex<Option<Duration>>,
}

impl RecordingHost {
    pub(crate) fn accepts(&self) -> bool {
        !self.stopped_accepting.load(Ordering::SeqCst)
    }

    pub(crate) fn dispatches(&self) -> bool {
        !self.paused_dispatch.load(Ordering::SeqCst)
    }

    pub(crate) fn waited(&self) -> Option<Duration> {
        *self.waited.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn fail_from_now_on(&self) {
        self.fails.store(true, Ordering::SeqCst);
    }
}

impl SwitchHost for RecordingHost {
    fn stop_accepting(&self) {
        self.stopped_accepting.store(true, Ordering::SeqCst);
    }

    fn resume_accepting(&self) {
        self.stopped_accepting.store(false, Ordering::SeqCst);
    }

    fn pause_dispatch(&self) {
        self.paused_dispatch.store(true, Ordering::SeqCst);
    }

    fn resume_dispatch(&self) {
        self.paused_dispatch.store(false, Ordering::SeqCst);
    }

    fn finish_deliveries(&self, timeout: Duration) -> BoxFuture<'_, Result<(), Box<dyn Error + Send + Sync>>> {
        *self.waited.lock().unwrap_or_else(PoisonError::into_inner) = Some(timeout);
        let result = if self.fails.load(Ordering::SeqCst) { Err("the disk is full".into()) } else { Ok(()) };
        Box::pin(async move { result })
    }
}

#[derive(Default)]
pub(crate) struct RecordingActivator {
    calls: Mutex<Vec<(&'static str, Uuid)>>,
}

impl RecordingActivator {
    pub(crate) fn calls(&self) -> Vec<(&'static str, Uuid)> {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn note(&self, call: &'static str, switch_id: Uuid) {
        self.calls.lock().unwrap_or_else(PoisonError::into_inner).push((call, switch_id));
    }
}

impl SwitchActivator for RecordingActivator {
    fn activate(&self, request: ActivationRequest<'_>) -> Result<Activation, PortabilityError> {
        self.note("activate", request.switch_id);
        let patch = format!("{} to {}", request.source.backend.name(), request.target.backend.name());
        Ok(Activation::CutoverPatch { patch, summary: "Apply the patch.".to_owned() })
    }

    fn restore(&self, switch_id: Uuid) -> Result<(), PortabilityError> {
        self.note("restore", switch_id);
        Ok(())
    }

    fn forget(&self, switch_id: Uuid) -> Result<(), PortabilityError> {
        self.note("forget", switch_id);
        Ok(())
    }
}
