use std::path::PathBuf;
use std::time::Duration;

use eggmail_storage::connection_string::ConnectionString;
use eggmail_storage::options::{
    ContentOptions, HistoryOptions, InboundRetentionOptions, MAX_PRESSURE_SAMPLES, MailOptions, PostgresOptions,
    QueueOptions, RetentionOptions, SqliteOptions,
};
use eggmail_storage::{StorageBackend, StorageOptions};

use super::problems::Problems;
use super::reader::SettingsReader;
use super::values::named_values;

const DAY: Duration = Duration::from_hours(24);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ContentMode {
    Retain,
    None,
}

named_values!(ContentMode { "Retain" => Self::Retain, "None" => Self::None });

#[derive(Clone, Copy, PartialEq, Eq)]
enum MigrateMode {
    Auto,
    Never,
}

named_values!(MigrateMode { "Auto" => Self::Auto, "Never" => Self::Never });

pub fn read_storage(reader: &SettingsReader<'_>) -> StorageOptions {
    let default = StorageOptions::default();
    StorageOptions {
        backend: reader.value("Storage:Backend", default.backend),
        history: HistoryOptions {
            mode: reader.value("History:Mode", default.history.mode),
            recent_events: reader.value("History:RecentEvents", default.history.recent_events),
        },
        retention: read_retention(reader, default.retention),
        sqlite: read_sqlite(reader, default.sqlite),
        postgres: read_postgres(reader, default.postgres),
        content: read_content(reader, default.content),
        queue: QueueOptions { max_lifetime: read_queue_lifetime(reader, default.queue.max_lifetime), ..default.queue },
        inbound: InboundRetentionOptions {
            retention_days: reader.value("Inbound:RetentionDays", default.inbound.retention_days),
            max_retention_days: reader.value("Inbound:MaxRetentionDays", default.inbound.max_retention_days),
        },
        mail: read_mail(reader, default.mail),
    }
}

fn read_queue_lifetime(reader: &SettingsReader<'_>, default: Duration) -> Duration {
    let in_days = reader.optional::<u32>("Queue:MaxLifetimeDays").map(|days| DAY * days);
    reader.optional("Queue:MaxLifetime").or(in_days).unwrap_or(default)
}

fn read_retention(reader: &SettingsReader<'_>, default: RetentionOptions) -> RetentionOptions {
    let top_hourly = reader.value("Stats:RecipientDomainTopNHourly", default.recipient_domain_top_n_hourly);
    let top_daily = reader.value("Stats:RecipientDomainTopNDaily", default.recipient_domain_top_n_daily);
    RetentionOptions {
        metadata_days: reader.value("Retention:MetadataDays", default.metadata_days),
        usage_days: reader.value("Retention:UsageDays", default.usage_days),
        stats_hourly_days: reader.value("Stats:HourlyRetentionDays", default.stats_hourly_days),
        stats_daily_days: reader.value("Stats:DailyRetentionDays", default.stats_daily_days),
        webhook_outbox_days: reader.value("Webhooks:OutboxRetentionDays", default.webhook_outbox_days),
        webhook_attempt_log_days: reader.value("Webhooks:AttemptLogDays", default.webhook_attempt_log_days),
        recipient_domain_top_n_hourly: top_hourly,
        recipient_domain_top_n_daily: top_daily,
        max_series_per_hour: reader.value("Stats:MaxSeriesPerHour", default.max_series_per_hour),
    }
}

fn read_content(reader: &SettingsReader<'_>, default: ContentOptions) -> ContentOptions {
    let attachments_allowed = reader.value("Content:AllowAttachmentStorage", default.allow_attachment_storage);
    ContentOptions {
        retain: reader.value("Content:Mode", ContentMode::Retain) == ContentMode::Retain,
        retention_days: reader.value("Content:RetentionDays", default.retention_days),
        store_attachments: reader.value("Content:StoreAttachments", default.store_attachments),
        allow_attachment_storage: attachments_allowed,
        max_stored_body_bytes: reader.value("Content:MaxStoredBodyBytes", default.max_stored_body_bytes),
        store_subject: reader.value("Content:StoreSubject", default.store_subject),
    }
}

fn read_mail(reader: &SettingsReader<'_>, default: MailOptions) -> MailOptions {
    MailOptions {
        discarded_days: reader.value("Mail:DiscardedDays", default.discarded_days),
        removal_days: reader.value("Mail:RemovalDays", default.removal_days),
        activity_days: reader.value("Mail:ActivityDays", default.activity_days),
        object_delete_delay_days: reader.value("Mail:ObjectDeleteDelayDays", default.object_delete_delay_days),
    }
}

fn read_sqlite(reader: &SettingsReader<'_>, default: SqliteOptions) -> SqliteOptions {
    let batch_size = reader.value("Sqlite:RetentionDeleteBatchSize", default.retention_delete_batch_size);
    SqliteOptions {
        data_directory: reader.value::<PathBuf>("Sqlite:DataDirectory", default.data_directory),
        sync_mode: reader.value("Sqlite:SyncMode", default.sync_mode),
        config_sync_mode: reader.value("Sqlite:ConfigSyncMode", default.config_sync_mode),
        queue_persistence: reader.value("Sqlite:QueuePersistence", default.queue_persistence),
        quick_check: reader.value("Sqlite:QuickCheck", default.quick_check),
        copy_before_upgrade: reader.value("Sqlite:CopyBeforeUpgrade", default.copy_before_upgrade),
        stats_flush_interval: reader.value("Sqlite:StatsFlushInterval", default.stats_flush_interval),
        retention_delete_batch_size: batch_size,
        retention_delete_pause: reader.value("Sqlite:RetentionDeletePause", default.retention_delete_pause),
        pressure_queue_depth: reader.value("Sqlite:PressureQueueDepth", default.pressure_queue_depth),
        pressure_queue_duration: reader.value("Sqlite:PressureQueueDuration", default.pressure_queue_duration),
        pressure_commit_p99: reader.value("Sqlite:PressureCommitP99", default.pressure_commit_p99),
        pressure_window: reader.value("Sqlite:PressureWindow", default.pressure_window),
        ..default
    }
}

fn read_postgres(reader: &SettingsReader<'_>, default: PostgresOptions) -> PostgresOptions {
    let key = |name: &str| format!("Storage:Postgres:{name}");
    let seconds = |name: &str, default: Duration| {
        Duration::from_secs(u64::from(reader.value::<u32>(&key(name), u32::try_from(default.as_secs()).unwrap_or(1))))
    };
    let span = |name: &str, default: Duration| reader.value::<Duration>(&key(name), default);
    PostgresOptions {
        owner_connection_string: reader.optional(&key("OwnerConnectionString")),
        runtime_connection_string: reader.optional(&key("RuntimeConnectionString")),
        auto_migrate: reader.value("Mail:Database:Migrate", MigrateMode::Auto) == MigrateMode::Auto,
        max_pool_size: reader.value(&key("MaxPoolSize"), default.max_pool_size),
        partitions_ahead_days: reader.value(&key("PartitionsAheadDays"), default.partitions_ahead_days),
        stats_flush_interval: span("StatsFlushInterval", default.stats_flush_interval),
        retention_delete_batch_size: reader
            .value(&key("RetentionDeleteBatchSize"), default.retention_delete_batch_size),
        retention_delete_pause: span("RetentionDeletePause", default.retention_delete_pause),
        command_timeout: seconds("CommandTimeoutSeconds", default.command_timeout),
        read_only_connection_string: reader.optional(&key("ReadOnlyConnectionString")),
        read_only_statement_timeout: seconds("ReadOnlyStatementTimeoutSeconds", default.read_only_statement_timeout),
        read_only_idle_in_transaction_timeout: seconds(
            "ReadOnlyIdleInTransactionTimeoutSeconds",
            default.read_only_idle_in_transaction_timeout,
        ),
        read_only_max_pool_size: reader.value(&key("ReadOnlyMaxPoolSize"), default.read_only_max_pool_size),
        pressure_window: span("PressureWindow", default.pressure_window),
        pressure_sample_interval: span("PressureSampleInterval", default.pressure_sample_interval),
        pressure_waiting_percent: reader.value(&key("PressureWaitingPercent"), default.pressure_waiting_percent),
    }
}

pub fn check_storage(storage: &StorageOptions, problems: &mut Problems) {
    let inbound = &storage.inbound;
    problems.add_unless(
        inbound.max_retention_days == 0 || (1..=inbound.max_retention_days).contains(&inbound.retention_days),
        "Inbound:RetentionDays must be between 1 and Inbound:MaxRetentionDays when that ceiling is set.",
    );
    let content = &storage.content;
    problems.add_unless(
        (6..=30).contains(&content.retention_days),
        format!("Content:RetentionDays must be between 6 and 30 (no unlimited value), not {}.", content.retention_days),
    );
    problems.add_unless(content.max_stored_body_bytes >= 1024, "Content:MaxStoredBodyBytes must be at least 1024.");
    problems.add_unless(storage.retention.max_series_per_hour >= 1, "Stats:MaxSeriesPerHour must be at least 1.");
    let lifetime = storage.queue.max_lifetime;
    problems.add_unless(!lifetime.is_zero(), "Queue:MaxLifetime must be positive.");
    problems.add_unless(
        lifetime < DAY * content.retention_days || !storage.records_history(),
        "Queue:MaxLifetime must be shorter than Content:RetentionDays so content outlives the queue.",
    );
    check_postgres(storage, problems);
    check_sqlite(&storage.sqlite, problems);
}

fn check_postgres(storage: &StorageOptions, problems: &mut Problems) {
    let postgres = &storage.postgres;
    problems.add_unless(
        storage.backend != StorageBackend::Postgres || postgres.runtime_connection_string.is_some(),
        "Storage:Postgres:RuntimeConnectionString is required when Storage:Backend=Postgres.",
    );
    check_connection_strings(postgres, problems);
    let at_least_one = [
        ("MaxPoolSize", postgres.max_pool_size >= 1),
        ("ReadOnlyMaxPoolSize", postgres.read_only_max_pool_size >= 1),
        ("RetentionDeleteBatchSize", postgres.retention_delete_batch_size >= 1),
        ("CommandTimeoutSeconds", !postgres.command_timeout.is_zero()),
        ("ReadOnlyStatementTimeoutSeconds", !postgres.read_only_statement_timeout.is_zero()),
        ("ReadOnlyIdleInTransactionTimeoutSeconds", !postgres.read_only_idle_in_transaction_timeout.is_zero()),
    ];
    for (name, is_positive) in at_least_one {
        problems.add_unless(is_positive, format!("Storage:Postgres:{name} must be at least 1."));
    }

    let (window, interval) = (postgres.pressure_window, postgres.pressure_sample_interval);
    problems.add_unless(
        interval >= Duration::from_secs(1),
        "Storage:Postgres:PressureSampleInterval must be at least 1 second.",
    );
    let longest = interval.saturating_mul(u32::try_from(MAX_PRESSURE_SAMPLES).unwrap_or(u32::MAX));
    problems.add_unless(
        window >= interval && window <= longest,
        format!(
            "Storage:Postgres:PressureWindow must be between one and {MAX_PRESSURE_SAMPLES} times \
             Storage:Postgres:PressureSampleInterval."
        ),
    );
    problems.add_unless(
        (1..=100).contains(&postgres.pressure_waiting_percent),
        "Storage:Postgres:PressureWaitingPercent must be between 1 and 100.",
    );
}

fn check_connection_strings(postgres: &PostgresOptions, problems: &mut Problems) {
    let connections = [
        ("OwnerConnectionString", &postgres.owner_connection_string),
        ("RuntimeConnectionString", &postgres.runtime_connection_string),
        ("ReadOnlyConnectionString", &postgres.read_only_connection_string),
    ];
    for (name, text) in connections {
        let Some(text) = text else {
            continue;
        };
        match ConnectionString::parse(text) {
            Err(_) => problems.add(format!("Storage:Postgres:{name} is not a valid connection string.")),
            Ok(connection) => problems.add_unless(
                name != "ReadOnlyConnectionString" || connection.user().is_some_and(|user| !user.trim().is_empty()),
                format!("Storage:Postgres:{name} must name the role to connect as (Username=...)."),
            ),
        }
    }
}

fn check_sqlite(sqlite: &SqliteOptions, problems: &mut Problems) {
    problems.add_unless(sqlite.retention_delete_batch_size >= 1, "Sqlite:RetentionDeleteBatchSize must be at least 1.");
    problems.add_unless(
        (1..=sqlite.writer_queue_capacity).contains(&sqlite.pressure_queue_depth),
        format!(
            "Sqlite:PressureQueueDepth must be between 1 and the writer queue capacity ({}).",
            sqlite.writer_queue_capacity
        ),
    );
    problems.add_unless(!sqlite.pressure_commit_p99.is_zero(), "Sqlite:PressureCommitP99 must be positive.");
    problems.add_unless(!sqlite.pressure_window.is_zero(), "Sqlite:PressureWindow must be positive.");
}

#[derive(Debug, Clone)]
pub struct BackupSettings {
    pub enabled: bool,
    pub interval: Duration,
    pub copies_kept: usize,
    pub directory: Option<PathBuf>,
}

impl BackupSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        let hours: f64 = reader.value("Backup:IntervalHours", 24.0);
        Self {
            enabled: reader.value("Backup:Enabled", true),
            interval: Duration::try_from_secs_f64(hours * 3600.0).unwrap_or_default(),
            copies_kept: reader.value("Backup:Keep", 3),
            directory: reader.optional("Backup:Directory"),
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        problems.add_unless(!self.enabled || !self.interval.is_zero(), "Backup:IntervalHours must be positive.");
        problems.add_unless(!self.enabled || self.copies_kept >= 1, "Backup:Keep must be at least 1.");
    }
}

#[derive(Debug, Clone)]
pub struct SwitchSettings {
    pub quiesce_timeout: Duration,
    pub bundle_directory: Option<PathBuf>,
}

impl SwitchSettings {
    pub(super) fn read(reader: &SettingsReader<'_>) -> Self {
        Self {
            quiesce_timeout: Duration::from_secs(reader.value("Switch:QuiesceTimeoutSeconds", 30)),
            bundle_directory: reader.optional("Switch:BundleDirectory"),
        }
    }

    pub(super) fn check(&self, problems: &mut Problems) {
        problems.add_unless(!self.quiesce_timeout.is_zero(), "Switch:QuiesceTimeoutSeconds must be at least 1.");
    }
}
