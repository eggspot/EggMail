use std::path::PathBuf;
use std::time::Duration;

use time::OffsetDateTime;

use crate::error::{Result, StorageError};
use crate::rules::statistics::day_cutoff;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);

pub const MAX_PRESSURE_SAMPLES: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum StorageBackend {
    #[default]
    Sqlite,
    Postgres,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryMode {
    StatsOnly,
    #[default]
    Full,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SqliteSyncMode {
    Off,
    Normal,
    Full,
}

impl StorageBackend {
    pub fn name(self) -> &'static str {
        match self {
            Self::Sqlite => "Sqlite",
            Self::Postgres => "Postgres",
        }
    }
}

impl HistoryMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::StatsOnly => "StatsOnly",
            Self::Full => "Full",
        }
    }
}

impl SqliteSyncMode {
    pub fn name(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Normal => "Normal",
            Self::Full => "Full",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum QueuePersistence {
    #[default]
    Persistent,
    Memory,
}

impl QueuePersistence {
    pub fn name(self) -> &'static str {
        match self {
            Self::Persistent => "Persistent",
            Self::Memory => "Memory",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct StorageOptions {
    pub backend: StorageBackend,
    pub history: HistoryOptions,
    pub retention: RetentionOptions,
    pub sqlite: SqliteOptions,
    pub postgres: PostgresOptions,
    pub content: ContentOptions,
    pub queue: QueueOptions,
    pub inbound: InboundRetentionOptions,
    pub mail: MailOptions,
}

#[derive(Debug, Clone, PartialEq)]
pub struct HistoryOptions {
    pub mode: HistoryMode,
    pub recent_events: usize,
}

impl Default for HistoryOptions {
    fn default() -> Self {
        Self { mode: HistoryMode::Full, recent_events: 1000 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct QueueOptions {
    pub max_lifetime: Duration,
    pub idempotency_key_lifetime: Duration,
}

impl Default for QueueOptions {
    fn default() -> Self {
        Self { max_lifetime: 5 * DAY, idempotency_key_lifetime: DAY }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct InboundRetentionOptions {
    pub retention_days: u32,
    pub max_retention_days: u32,
}

impl Default for InboundRetentionOptions {
    fn default() -> Self {
        Self { retention_days: 7, max_retention_days: 0 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ContentOptions {
    pub retain: bool,
    pub retention_days: u32,
    pub store_attachments: bool,
    pub allow_attachment_storage: bool,
    pub max_stored_body_bytes: usize,
    pub store_subject: bool,
}

impl Default for ContentOptions {
    fn default() -> Self {
        Self {
            retain: true,
            retention_days: 7,
            store_attachments: false,
            allow_attachment_storage: false,
            max_stored_body_bytes: 256 * 1024,
            store_subject: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RetentionOptions {
    pub metadata_days: u32,
    pub stats_hourly_days: u32,
    pub stats_daily_days: u32,
    pub usage_days: u32,
    pub webhook_outbox_days: u32,
    pub webhook_attempt_log_days: u32,
    pub recipient_domain_top_n_hourly: usize,
    pub recipient_domain_top_n_daily: usize,
    pub max_series_per_hour: usize,
}

impl Default for RetentionOptions {
    fn default() -> Self {
        Self {
            metadata_days: 30,
            stats_hourly_days: 30,
            stats_daily_days: 400,
            usage_days: 400,
            webhook_outbox_days: 7,
            webhook_attempt_log_days: 7,
            recipient_domain_top_n_hourly: 20,
            recipient_domain_top_n_daily: 10,
            max_series_per_hour: 200_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct MailOptions {
    pub discarded_days: u32,
    pub removal_days: u32,
    pub activity_days: u32,
    pub object_delete_delay_days: u32,
}

impl Default for MailOptions {
    fn default() -> Self {
        Self { discarded_days: 30, removal_days: 60, activity_days: 90, object_delete_delay_days: 14 }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SqliteOptions {
    pub data_directory: PathBuf,
    pub sync_mode: SqliteSyncMode,
    pub config_sync_mode: SqliteSyncMode,
    pub queue_persistence: QueuePersistence,
    pub quick_check: bool,
    pub copy_before_upgrade: bool,
    pub writer_batch_window: Duration,
    pub writer_max_batch: usize,
    pub writer_queue_capacity: usize,
    pub retention_delete_batch_size: usize,
    pub retention_delete_pause: Duration,
    pub busy_timeout: Duration,
    pub journal_size_limit_bytes: u64,
    pub stats_flush_interval: Duration,
    pub pressure_queue_depth: usize,
    pub pressure_queue_duration: Duration,
    pub pressure_commit_p99: Duration,
    pub pressure_window: Duration,
    pub max_page_count: Option<u32>,
}

impl Default for SqliteOptions {
    fn default() -> Self {
        Self {
            data_directory: PathBuf::from("/data"),
            sync_mode: SqliteSyncMode::Off,
            config_sync_mode: SqliteSyncMode::Full,
            queue_persistence: QueuePersistence::Persistent,
            quick_check: true,
            copy_before_upgrade: true,
            writer_batch_window: Duration::from_millis(2),
            writer_max_batch: 512,
            writer_queue_capacity: 8192,
            retention_delete_batch_size: 5000,
            retention_delete_pause: Duration::from_millis(20),
            busy_timeout: Duration::from_secs(5),
            journal_size_limit_bytes: 64 * 1024 * 1024,
            stats_flush_interval: Duration::from_secs(10),
            pressure_queue_depth: 1000,
            pressure_queue_duration: Duration::from_mins(5),
            pressure_commit_p99: Duration::from_millis(100),
            pressure_window: Duration::from_mins(5),
            max_page_count: None,
        }
    }
}

#[derive(Clone, PartialEq)]
pub struct PostgresOptions {
    pub owner_connection_string: Option<String>,
    pub runtime_connection_string: Option<String>,
    pub auto_migrate: bool,
    pub max_pool_size: usize,
    pub partitions_ahead_days: u32,
    pub stats_flush_interval: Duration,
    pub retention_delete_batch_size: usize,
    pub retention_delete_pause: Duration,
    pub command_timeout: Duration,
    pub read_only_connection_string: Option<String>,
    pub read_only_statement_timeout: Duration,
    pub read_only_idle_in_transaction_timeout: Duration,
    pub read_only_max_pool_size: usize,
    pub pressure_window: Duration,
    pub pressure_sample_interval: Duration,
    pub pressure_waiting_percent: u32,
}

impl Default for PostgresOptions {
    fn default() -> Self {
        Self {
            owner_connection_string: None,
            runtime_connection_string: None,
            auto_migrate: true,
            max_pool_size: 32,
            partitions_ahead_days: 7,
            stats_flush_interval: Duration::from_secs(10),
            retention_delete_batch_size: 5000,
            retention_delete_pause: Duration::from_millis(20),
            command_timeout: Duration::from_secs(30),
            read_only_connection_string: None,
            read_only_statement_timeout: Duration::from_secs(5),
            read_only_idle_in_transaction_timeout: Duration::from_secs(10),
            read_only_max_pool_size: 8,
            pressure_window: Duration::from_mins(5),
            pressure_sample_interval: Duration::from_secs(5),
            pressure_waiting_percent: 50,
        }
    }
}

impl std::fmt::Debug for PostgresOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PostgresOptions")
            .field("auto_migrate", &self.auto_migrate)
            .field("max_pool_size", &self.max_pool_size)
            .field("partitions_ahead_days", &self.partitions_ahead_days)
            .field("has_owner_connection", &self.owner_connection_string.is_some())
            .field("has_runtime_connection", &self.runtime_connection_string.is_some())
            .field("has_read_only_connection", &self.read_only_connection_string.is_some())
            .finish_non_exhaustive()
    }
}

impl StorageOptions {
    pub fn records_history(&self) -> bool {
        self.history.mode == HistoryMode::Full
    }

    pub fn validate(&self) -> Result<()> {
        self.validate_retention()?;
        self.validate_queue()?;
        self.validate_sqlite()?;
        self.validate_postgres()
    }

    pub fn first_day_with_content(&self, now: OffsetDateTime) -> i64 {
        let kept_for = [self.content.retention_days, self.retention.metadata_days];
        kept_for.into_iter().filter_map(|days| day_cutoff(now, days)).max().unwrap_or_default()
    }

    pub fn unlimited_retention_settings(&self) -> Vec<&'static str> {
        [
            (self.retention.metadata_days, "Retention:MetadataDays"),
            (self.retention.stats_hourly_days, "Stats:HourlyRetentionDays"),
            (self.retention.stats_daily_days, "Stats:DailyRetentionDays"),
            (self.retention.usage_days, "Retention:UsageDays"),
            (self.retention.webhook_outbox_days, "Webhooks:OutboxRetentionDays"),
            (self.retention.webhook_attempt_log_days, "Webhooks:AttemptLogDays"),
            (self.inbound.retention_days, "Inbound:RetentionDays"),
            (self.mail.discarded_days, "Mail:DiscardedDays"),
            (self.mail.removal_days, "Mail:RemovalDays"),
            (self.mail.activity_days, "Mail:ActivityDays"),
        ]
        .into_iter()
        .filter(|(days, _)| *days == 0)
        .map(|(_, name)| name)
        .collect()
    }

    fn validate_retention(&self) -> Result<()> {
        let inbound = &self.inbound;
        let ceiling = inbound.max_retention_days;
        require(
            ceiling == 0 || (1..=ceiling).contains(&inbound.retention_days),
            "Inbound:RetentionDays must be between 1 and Inbound:MaxRetentionDays when a ceiling is set.",
        )?;
        require(self.retention.max_series_per_hour >= 1, "Stats:MaxSeriesPerHour must be at least 1.")?;
        require(
            (6..=30).contains(&self.content.retention_days),
            "Content:RetentionDays must be between 6 and 30 (no unlimited value, decision O).",
        )
    }

    fn validate_queue(&self) -> Result<()> {
        require(!self.queue.max_lifetime.is_zero(), "Queue:MaxLifetime must be positive.")?;
        require(!self.queue.idempotency_key_lifetime.is_zero(), "Queue:IdempotencyKeyLifetime must be positive.")
    }

    fn validate_sqlite(&self) -> Result<()> {
        let sqlite = &self.sqlite;
        require(
            sqlite.writer_max_batch >= 1 && sqlite.writer_queue_capacity >= 1,
            "Sqlite writer batch/queue options must be positive.",
        )?;
        require(
            sqlite.pressure_queue_depth >= 1
                && !sqlite.pressure_commit_p99.is_zero()
                && !sqlite.pressure_window.is_zero(),
            "Sqlite pressure thresholds must be positive (Sqlite:PressureQueueDuration may be zero).",
        )
    }

    fn validate_postgres(&self) -> Result<()> {
        let postgres = &self.postgres;
        let interval = postgres.pressure_sample_interval;
        let longest_window = interval.saturating_mul(MAX_PRESSURE_SAMPLES as u32);
        require(
            interval >= Duration::from_secs(1)
                && (interval..=longest_window).contains(&postgres.pressure_window)
                && (1..=100).contains(&postgres.pressure_waiting_percent),
            &format!(
                "Postgres pressure options out of range (sample interval at least 1 s, window between one and \
                 {MAX_PRESSURE_SAMPLES} intervals, waiting percent 1 to 100)."
            ),
        )
    }
}

fn require(condition: bool, message: &str) -> Result<()> {
    if condition { Ok(()) } else { Err(StorageError::invalid_input(message)) }
}
