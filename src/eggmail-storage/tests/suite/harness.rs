use std::error::Error;
use std::future::Future;
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use bytes::Bytes;
use eggmail_core::{BoxFuture, Clock as _, EmailAddress, LogLevel, MtaLog, futures, ids};
use eggmail_storage::options::{HistoryMode, SqliteSyncMode, StorageBackend, StorageOptions};
use eggmail_storage::records::{
    AcceptedMessage, AcceptedRecipient, AttachmentInfo, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome,
    IdempotencyKey, IntakeResult, MaintenanceReport, MessageContent, MessageDetail, MessageEvent, MessageEventType,
    MessageSource, QueueStatistics, RecentEvent, RecordedContent, StatCounter, StatPeriod, StatRow, StorageHealth,
    StoredBody, TlsInfo, WebhookEndpoint, WebhookEventDraft, WebhookOutboxItem,
};
use eggmail_storage::transfer::TransferTable;
use eggmail_storage::{Storage, StorageEnvironment, StorageError};
use eggmail_testkit::{ManualClock, PostgresDatabase, Random, accelerated};
use tempfile::TempDir;
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

pub(crate) const START: OffsetDateTime = datetime!(2026-10-12 12:30 UTC);
pub(crate) const TENANT_A: Uuid = Uuid::from_u128(0x0a00_0000_0000_4000_8000_0000_0000_000a);
pub(crate) const TENANT_B: Uuid = Uuid::from_u128(0x0b00_0000_0000_4000_8000_0000_0000_000b);
pub(crate) const MINUTE: Duration = Duration::from_secs(60);
pub(crate) const HOUR: Duration = Duration::from_secs(60 * 60);
pub(crate) const DAY: Duration = Duration::from_secs(24 * 60 * 60);

const TEST_TIMEOUT: Duration = Duration::from_secs(180);
const TIME_TO_STOP: Duration = Duration::from_secs(60);
const KNOWN_JOBS: [&str; 16] = [
    "retention.metadata",
    "retention.content",
    "retention.webhook_outbox",
    "retention.webhook_attempts",
    "stats.rollup",
    "stats.retention",
    "retention.usage",
    "idempotency.expired",
    "inbound_retention",
    "mail.retention",
    "partitions.create",
    "analyze.history",
    "queue.leases",
    "queue.reconcile",
    "vacuum.incremental",
    "wal.checkpoint",
];

macro_rules! run_on {
    ($name:ident, $store:ident, $body:block, $($variant:ident: $place:ident, $mode:ident;)+) => {
        mod $name {
            #[allow(unused_imports)]
            use super::*;

            async fn scenario($store: $crate::harness::TestStore) $body

            $(#[test]
            fn $variant() {
                $crate::harness::run(
                    $crate::harness::Kind::$place,
                    eggmail_storage::options::HistoryMode::$mode,
                    scenario,
                );
            })+
        }
    };
}

macro_rules! on_every_store {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            sqlite: Sqlite, Full;
            sqlite_without_history: Sqlite, StatsOnly;
            sqlite_in_memory: SqliteInMemory, Full;
            postgres: Postgres, Full;
            postgres_without_history: Postgres, StatsOnly;
        })+
    };
}

macro_rules! on_full_stores {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            sqlite: Sqlite, Full;
            sqlite_in_memory: SqliteInMemory, Full;
            postgres: Postgres, Full;
        })+
    };
}

macro_rules! on_stores_without_history {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            sqlite: Sqlite, StatsOnly;
            postgres: Postgres, StatsOnly;
        })+
    };
}

macro_rules! on_persistent_stores {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            sqlite: Sqlite, Full;
            postgres: Postgres, Full;
        })+
    };
}

macro_rules! on_sqlite_store {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            sqlite: Sqlite, Full;
        })+
    };
}

macro_rules! on_postgres_store {
    ($(async fn $name:ident($store:ident) $body:block)+) => {
        $(run_on! { $name, $store, $body,
            postgres: Postgres, Full;
        })+
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    Sqlite,
    SqliteInMemory,
    Postgres,
}

pub(crate) fn run<F: Future<Output = ()>>(kind: Kind, mode: HistoryMode, scenario: impl FnOnce(TestStore) -> F) {
    let runtime =
        tokio::runtime::Builder::new_multi_thread().worker_threads(4).enable_all().build().expect("a runtime starts");
    let directory = TempDir::new().expect("a temporary folder");
    runtime.block_on(async {
        let database = match kind {
            Kind::Postgres => match PostgresDatabase::create().await {
                Some(database) => Some(Arc::new(database)),
                None => return,
            },
            Kind::Sqlite | Kind::SqliteInMemory => None,
        };
        let store = TestStore::open(kind, mode, database.clone(), directory.path()).await;
        let time_limit = TEST_TIMEOUT * u32::try_from(accelerated::scaled(1)).unwrap_or(u32::MAX);
        tokio::time::timeout(time_limit, scenario(store)).await.expect("the test finishes in time");
        if let Some(database) = database.and_then(Arc::into_inner) {
            database.remove().await;
        }
    });
    stop(runtime);
    remove_when_closed(directory.path());
}

fn stop(runtime: tokio::runtime::Runtime) {
    let started = Instant::now();
    runtime.shutdown_timeout(TIME_TO_STOP);
    assert!(started.elapsed() < TIME_TO_STOP, "a blocking task of the test never ended");
}

fn remove_when_closed(directory: &Path) {
    for _ in 0..100 {
        if std::fs::remove_dir_all(directory).is_ok() || !directory.exists() {
            return;
        }

        std::thread::sleep(Duration::from_millis(20));
    }
}

#[derive(Default)]
pub(crate) struct RecordedLog {
    entries: Mutex<Vec<(LogLevel, String)>>,
}

impl RecordedLog {
    pub(crate) fn messages(&self, wanted: LogLevel) -> Vec<String> {
        let entries = self.entries.lock().unwrap_or_else(PoisonError::into_inner);
        entries.iter().filter(|(level, _)| *level == wanted).map(|(_, message)| message.clone()).collect()
    }
}

impl MtaLog for RecordedLog {
    fn is_enabled(&self, _level: LogLevel) -> bool {
        true
    }

    fn write(&self, level: LogLevel, _source: &str, message: &str, _error: Option<&(dyn Error + 'static)>) {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner).push((level, message.to_owned()));
    }
}

pub(crate) struct Claim<'a> {
    pub(crate) owner: &'a str,
    pub(crate) max: usize,
    pub(crate) lease: Duration,
    pub(crate) now: Option<OffsetDateTime>,
}

impl Default for Claim<'_> {
    fn default() -> Self {
        Self { owner: "worker-1", max: 100, lease: MINUTE, now: None }
    }
}

pub(crate) struct TestStore {
    pub(crate) storage: Storage,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) log: Arc<RecordedLog>,
    pub(crate) options: StorageOptions,
    pub(crate) kind: Kind,
    pub(crate) database: Option<Arc<PostgresDatabase>>,
    directory: PathBuf,
    messages: AtomicU64,
}

impl Deref for TestStore {
    type Target = Storage;

    fn deref(&self) -> &Storage {
        &self.storage
    }
}

impl TestStore {
    async fn open(kind: Kind, mode: HistoryMode, database: Option<Arc<PostgresDatabase>>, directory: &Path) -> Self {
        let mut options = StorageOptions::default();
        options.history.mode = mode;
        options.sqlite.data_directory = directory.join("data");
        options.sqlite.sync_mode = SqliteSyncMode::Off;
        options.sqlite.config_sync_mode = SqliteSyncMode::Off;
        options.sqlite.stats_flush_interval = Duration::ZERO;
        options.postgres.stats_flush_interval = Duration::ZERO;
        options.postgres.partitions_ahead_days = 1;
        options.postgres.max_pool_size = 8;
        if let Some(database) = &database {
            options.backend = StorageBackend::Postgres;
            options.postgres.owner_connection_string = Some(database.connection_string());
        }

        let clock = Arc::new(ManualClock::starting_at(START));
        let log = Arc::new(RecordedLog::default());
        let storage = open_storage(kind, &options, &clock, &log).await.expect("the store opens");
        Self {
            storage,
            clock,
            log,
            options,
            kind,
            database,
            directory: directory.to_path_buf(),
            messages: AtomicU64::new(0),
        }
    }

    pub(crate) async fn try_reopen(mut self, change: impl FnOnce(&mut StorageOptions)) -> Result<Self, StorageError> {
        self.storage.close().await;
        change(&mut self.options);
        self.storage = open_storage(self.kind, &self.options, &self.clock, &self.log).await?;
        Ok(self)
    }

    pub(crate) async fn reopen_with(self, change: impl FnOnce(&mut StorageOptions)) -> Self {
        self.try_reopen(change).await.expect("the store opens again")
    }

    pub(crate) async fn reopen(self) -> Self {
        self.reopen_with(|_| {}).await
    }

    pub(crate) async fn try_open_another(
        &self,
        change: impl FnOnce(&mut StorageOptions),
    ) -> Result<Storage, StorageError> {
        let mut options = self.options.clone();
        change(&mut options);
        open_storage(self.kind, &options, &self.clock, &self.log).await
    }

    pub(crate) async fn open_another(&self, change: impl FnOnce(&mut StorageOptions)) -> Storage {
        self.try_open_another(change).await.expect("another store opens")
    }

    pub(crate) async fn kill(self) -> Self {
        let Self { storage, clock, log, options, kind, database, directory, messages } = self;
        let queue = storage.queue.clone();
        drop(storage);
        queue.release_owned_leases("nobody").await.expect("earlier writes are finished");
        drop(queue);
        if let Some(database) = &database {
            database.wait_until_unused().await;
        }

        let storage = open_storage(kind, &options, &clock, &log).await.expect("the store opens again");
        Self { storage, clock, log, options, kind, database, directory, messages }
    }

    pub(crate) fn directory(&self) -> PathBuf {
        self.directory.clone()
    }

    pub(crate) fn file(&self, name: &str) -> PathBuf {
        self.options.sqlite.data_directory.join(name)
    }

    pub(crate) fn sqlite(&self, name: &str) -> rusqlite::Connection {
        rusqlite::Connection::open(self.file(name)).expect("the SQLite file opens")
    }

    pub(crate) fn stored_number(&self, name: &str, sql: &str) -> i64 {
        let read = self.sqlite(name).query_row(sql, [], |row| row.get(0));
        read.unwrap_or_else(|error| panic!("{sql}: {error}"))
    }

    pub(crate) fn is_full(&self) -> bool {
        self.options.records_history()
    }

    pub(crate) fn is_postgres(&self) -> bool {
        self.kind == Kind::Postgres
    }

    pub(crate) fn now(&self) -> OffsetDateTime {
        self.clock.now()
    }

    pub(crate) fn message(&self) -> AcceptedMessage {
        self.message_to(&["alice@example.org"])
    }

    pub(crate) fn message_to(&self, recipients: &[&str]) -> AcceptedMessage {
        self.message_at(self.now(), recipients)
    }

    pub(crate) fn message_at(&self, received_at: OffsetDateTime, recipients: &[&str]) -> AcceptedMessage {
        message_at(received_at, recipients, self.raw(2048))
    }

    pub(crate) fn raw(&self, size: usize) -> Bytes {
        Random::new(self.messages.fetch_add(1, Ordering::Relaxed)).bytes(size).into()
    }

    pub(crate) async fn accept(&self, message: AcceptedMessage) -> AcceptedMessage {
        let result = self.queue.accept(message.clone()).await.expect("the message is accepted");
        assert_eq!(result, IntakeResult::Accepted(message.message_id));
        message
    }

    pub(crate) async fn accept_to(&self, recipients: &[&str]) -> AcceptedMessage {
        self.accept(self.message_to(recipients)).await
    }

    pub(crate) async fn claim_with(&self, claim: Claim<'_>) -> Vec<ClaimedDelivery> {
        let now = claim.now.unwrap_or_else(|| self.now());
        self.queue.claim(claim.owner, claim.max, now, claim.lease).await.expect("deliveries are claimed")
    }

    pub(crate) async fn claim(&self) -> Vec<ClaimedDelivery> {
        self.claim_with(Claim::default()).await
    }

    pub(crate) async fn claim_one(&self) -> ClaimedDelivery {
        only(self.claim().await)
    }

    pub(crate) async fn claim_as(&self, owner: &str) -> Vec<ClaimedDelivery> {
        self.claim_with(Claim { owner, ..Claim::default() }).await
    }

    pub(crate) async fn claim_at(&self, now: OffsetDateTime) -> Vec<ClaimedDelivery> {
        self.claim_with(Claim { now: Some(now), ..Claim::default() }).await
    }

    pub(crate) fn attempt(&self, delivery: &ClaimedDelivery, outcome: DeliveryOutcome) -> DeliveryAttempt {
        DeliveryAttempt {
            smtp_code: (outcome == DeliveryOutcome::Delivered).then_some(250),
            mx_host: Some("mx.example.org".to_owned()),
            route: Some("direct".to_owned()),
            tls: Some(TlsInfo {
                used: true,
                version: Some("TLS1.3".to_owned()),
                cipher_suite: Some("TLS_AES_256_GCM_SHA384".to_owned()),
                peer_subject: Some("CN=mx.example.org".to_owned()),
                peer_issuer: Some("CN=Test CA".to_owned()),
                peer_sha256: Some("ABCD".to_owned()),
                verified: true,
                policy_applied: Some("may".to_owned()),
                start_tls_advertised: true,
                ..TlsInfo::default()
            }),
            duration: Duration::from_millis(120),
            ..DeliveryAttempt::new(delivery.delivery_id, outcome, self.now())
        }
    }

    pub(crate) async fn record(&self, delivery: &ClaimedDelivery, outcome: DeliveryOutcome) {
        self.record_attempt(self.attempt(delivery, outcome)).await;
    }

    pub(crate) async fn record_attempt(&self, attempt: DeliveryAttempt) {
        self.queue.record_attempt(attempt).await.expect("the attempt is recorded");
    }

    pub(crate) async fn defer(&self, delivery: &ClaimedDelivery, next_attempt_at: OffsetDateTime) {
        self.record(delivery, DeliveryOutcome::Deferred { next_attempt_at }).await;
    }

    pub(crate) async fn raw_of(&self, message_id: Uuid) -> Option<Bytes> {
        self.queue.raw(message_id).await.expect("the spool is readable")
    }

    pub(crate) async fn retained(&self, tenant_id: Uuid, message_id: Uuid) -> Option<Bytes> {
        let body = self.history.retained_raw(tenant_id, message_id).await.expect("the history is readable");
        body.map(|body| match body {
            StoredBody::Inline(raw) => raw,
            StoredBody::InObjectStorage { object_key } => panic!("the body is in object {object_key}"),
        })
    }

    pub(crate) async fn detail(&self, message_id: Uuid) -> Option<MessageDetail> {
        self.history.message(TENANT_A, message_id).await.expect("the history is readable")
    }

    pub(crate) async fn status(&self, message_id: Uuid) -> Option<String> {
        self.detail(message_id).await.map(|detail| detail.summary.status)
    }

    pub(crate) async fn events(&self, message_id: Uuid) -> Vec<MessageEvent> {
        self.history.events(TENANT_A, message_id).await.expect("the history is readable")
    }

    pub(crate) async fn event_types(&self, message_id: Uuid) -> Vec<MessageEventType> {
        self.events(message_id).await.into_iter().map(|event| event.event_type).collect()
    }

    pub(crate) async fn flush(&self) {
        self.statistics.flush().await.expect("the counters are saved");
    }

    pub(crate) async fn rows_in(&self, table: &str) -> i64 {
        let table = TransferTable::named(table).unwrap_or_else(|| panic!("{table} is a transferred table"));
        self.transfer.count(table, None).await.expect("the rows are counted")
    }

    pub(crate) async fn maintain(&self) -> Vec<MaintenanceReport> {
        let reports = self.maintenance.run(self.now()).await.expect("maintenance runs");
        for report in &reports {
            assert!(KNOWN_JOBS.contains(&report.job), "{} is a new job: add it with a test of its rule", report.job);
        }

        reports
    }

    pub(crate) async fn health(&self) -> StorageHealth {
        self.maintenance.health().await.expect("the health is known")
    }

    pub(crate) async fn hourly(&self, tenant_id: Option<Uuid>) -> Vec<StatRow> {
        self.flush().await;
        let until = self.now() + 2 * DAY;
        self.statistics
            .query(tenant_id, START - 30 * DAY, until, StatPeriod::Hour)
            .await
            .expect("the statistics are readable")
    }

    pub(crate) async fn recent_events(&self, tenant_id: Option<Uuid>, max: usize) -> Vec<RecentEvent> {
        self.statistics.recent_events(tenant_id, max).await.expect("the recent events are readable")
    }

    pub(crate) async fn queue_statistics(&self) -> QueueStatistics {
        self.queue.statistics().await.expect("the queue is readable")
    }

    pub(crate) async fn claim_webhooks_at(&self, now: OffsetDateTime) -> Vec<WebhookOutboxItem> {
        self.webhooks.claim("dispatcher", 100, now, MINUTE).await.expect("the outbox is readable")
    }

    pub(crate) async fn claim_webhooks(&self) -> Vec<WebhookOutboxItem> {
        self.claim_webhooks_at(self.now()).await
    }

    pub(crate) async fn add_endpoint(&self, tenant_id: Uuid, enabled: bool, event_types: &[&str]) -> Uuid {
        let endpoint = WebhookEndpoint { enabled, ..self.endpoint(tenant_id, event_types) };
        self.config.upsert_webhook_endpoint(&endpoint).await.expect("the endpoint is saved");
        endpoint.id
    }

    pub(crate) fn endpoint(&self, tenant_id: Uuid, event_types: &[&str]) -> WebhookEndpoint {
        let id = ids::new_id();
        WebhookEndpoint {
            id,
            tenant_id,
            url: format!("https://hooks.example.com/{}", id.simple()),
            secret_protected: vec![1, 2, 3],
            event_types: event_types.iter().map(|event_type| (*event_type).to_owned()).collect(),
            enabled: true,
            disabled_reason: None,
            disabled_at: None,
            created_at: self.now(),
            failing_since: None,
        }
    }
}

async fn open_storage(
    kind: Kind,
    options: &StorageOptions,
    clock: &Arc<ManualClock>,
    log: &Arc<RecordedLog>,
) -> Result<Storage, StorageError> {
    let environment = StorageEnvironment {
        clock: Arc::clone(clock) as _,
        log: Arc::clone(log) as _,
        ..StorageEnvironment::default()
    };
    match kind {
        Kind::SqliteInMemory => Storage::open_in_memory(options.clone(), environment).await,
        Kind::Sqlite | Kind::Postgres => Storage::open(options.clone(), environment).await,
    }
}

pub(crate) async fn together<F: Future + Send>(work: impl IntoIterator<Item = F>) -> Vec<F::Output> {
    futures::join_all(work.into_iter().map(|future| -> BoxFuture<'_, F::Output> { Box::pin(future) })).await
}

pub(crate) fn message_at(received_at: OffsetDateTime, recipients: &[&str], raw: Bytes) -> AcceptedMessage {
    AcceptedMessage {
        message_id: ids::new_id_at(received_at),
        tenant_id: TENANT_A,
        source: MessageSource::Api,
        envelope_from: address("sender@example.com"),
        recipients: recipients
            .iter()
            .map(|recipient| AcceptedRecipient {
                delivery_id: ids::new_id_at(received_at),
                address: address(recipient),
            })
            .collect(),
        raw,
        received_at,
        expires_at: received_at + 5 * DAY,
        idempotency: None,
        remote_address: Some("203.0.113.9".to_owned()),
        authenticated: Some("user".to_owned()),
        headers_utf8: false,
        content: Some(content("Hello world")),
        retain_raw: false,
        sending_domain: Some("example.com".to_owned()),
        sending_domain_id: None,
        message_id_header: None,
        tags: Vec::new(),
    }
}

pub(crate) fn address(text: &str) -> EmailAddress {
    if text.is_empty() {
        return EmailAddress::null();
    }

    EmailAddress::parse(text, true).unwrap_or_else(|error| panic!("{text}: {error}"))
}

pub(crate) fn content(subject: &str) -> MessageContent {
    MessageContent {
        subject: Some(subject.to_owned()),
        text: Some("plain body text".to_owned()),
        html: Some("<p>html body</p>".to_owned()),
        attachments: vec![AttachmentInfo {
            file_name: Some("a.pdf".to_owned()),
            content_type: Some("application/pdf".to_owned()),
            size: 1234,
            content_id: None,
        }],
        truncated: false,
    }
}

pub(crate) fn key(key: &str) -> Option<IdempotencyKey> {
    Some(IdempotencyKey { key: key.to_owned(), fingerprint: None, lifetime: None })
}

pub(crate) fn draft(event_type: &str) -> WebhookEventDraft {
    WebhookEventDraft { event_id: ids::new_id(), event_type: event_type.to_owned(), payload_json: "{}".to_owned() }
}

pub(crate) fn only<T: std::fmt::Debug>(mut items: Vec<T>) -> T {
    assert_eq!(items.len(), 1, "one item is expected: {items:?}");
    items.remove(0)
}

pub(crate) fn sorted<T: Ord>(items: impl IntoIterator<Item = T>) -> Vec<T> {
    let mut items: Vec<T> = items.into_iter().collect();
    items.sort();
    items
}

pub(crate) fn recorded(detail: &MessageDetail) -> &MessageContent {
    match &detail.content {
        RecordedContent::Available(content) => content,
        other => panic!("the content is {other:?}"),
    }
}

pub(crate) fn count(rows: &[StatRow], counter: StatCounter) -> i64 {
    rows.iter().map(|row| row.counts.get(counter)).sum()
}
