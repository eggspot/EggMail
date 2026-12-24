use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::AtomicU64;

use eggmail_core::{Clock, LogLevel, MtaLog};
use time::OffsetDateTime;
use tokio::sync::Mutex;

use super::webhooks::WebhookTargets;
use crate::engine::{Database, Dialect};
use crate::options::StorageOptions;
use crate::rules::statistics::{self, StatsAggregator, StatsBucketer};
use crate::transfer::gate::SwitchGate;

pub(crate) struct Shared {
    pub(crate) database: Database,
    pub(crate) options: StorageOptions,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) log: Arc<dyn MtaLog>,
    pub(crate) gate: SwitchGate,
    pub(crate) webhook_endpoint_version: AtomicU64,
    pub(crate) webhook_targets: WebhookTargets,
    pub(crate) counters: StatsAggregator,
    pub(crate) known_series: Mutex<StatsBucketer>,
}

impl Shared {
    pub(crate) fn new(
        database: Database,
        options: StorageOptions,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Self {
        Self {
            counters: StatsAggregator::new(&options.retention, &options.history),
            known_series: Mutex::new(StatsBucketer::new(&options.retention)),
            database,
            options,
            clock,
            log,
            gate: SwitchGate::default(),
            webhook_endpoint_version: AtomicU64::new(0),
            webhook_targets: WebhookTargets::default(),
        }
    }

    pub(crate) fn dialect(&self) -> Dialect {
        self.database.dialect()
    }

    pub(crate) fn write_log(&self, level: LogLevel, message: &str, error: Option<&(dyn Error + 'static)>) {
        let source = match self.dialect() {
            Dialect::Sqlite => "storage.sqlite",
            Dialect::Postgres => "storage.postgres",
        };
        self.log.write(level, source, message, error);
    }

    pub(crate) fn keeps_metadata_of(&self, day: i64, now: OffsetDateTime) -> bool {
        self.options.records_history()
            && statistics::day_cutoff(now, self.options.retention.metadata_days).is_none_or(|cutoff| day >= cutoff)
    }

    pub(crate) fn keeps_content_of(&self, day: i64, now: OffsetDateTime) -> bool {
        self.keeps_metadata_of(day, now)
            && statistics::day_cutoff(now, self.options.content.retention_days).is_none_or(|cutoff| day >= cutoff)
    }
}
