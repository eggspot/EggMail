use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use time::macros::format_description;

use super::config::ConfigStore;
use super::inbound_messages::InboundMessageStore;
use super::mail::MailStore;
use super::object_bodies;
use super::queue::QueueStore;
use super::shared::Shared;
use super::statistics::StatisticsStore;
use crate::engine::{Dialect, Part, Row, Session, Statement, Value, values};
use crate::error::{Result, StorageError};
use crate::postgres::pools::{self, PostgresPools};
use crate::postgres::{advisory_locks, migration, partitions};
use crate::records::{BodyKind, MaintenanceReport, StorageHealth};
use crate::rules::statistics as periods;
use crate::sqlite::file::SqliteFile;
use crate::sqlite::files::SqliteFiles;
use crate::{instants, schema};

const NO_HISTORY: &str = "history not recorded (StatsOnly)";
const UNLIMITED: &str = "unlimited";

const ROLL_UP: &str = "INSERT INTO stat_aggregate (daily, period_start, tenant_id, sending_domain, recipient_domain, \
    accepted, delivered, deferred, hard_bounce, soft_bounce, expired, complained, rejected, suppressed) \
    SELECT true, CAST($1 AS timestamptz), tenant_id, sending_domain, \
    CASE WHEN recipient_domain <> 'other' AND rank_of_domain <= $3 THEN recipient_domain ELSE 'other' END AS shown_domain, \
    CAST(SUM(accepted) AS bigint), CAST(SUM(delivered) AS bigint), CAST(SUM(deferred) AS bigint), \
    CAST(SUM(hard_bounce) AS bigint), CAST(SUM(soft_bounce) AS bigint), CAST(SUM(expired) AS bigint), \
    CAST(SUM(complained) AS bigint), CAST(SUM(rejected) AS bigint), CAST(SUM(suppressed) AS bigint) FROM (\
    SELECT totals.*, ROW_NUMBER() OVER (PARTITION BY tenant_id, sending_domain \
    ORDER BY CASE WHEN recipient_domain = 'other' THEN 1 ELSE 0 END, total DESC, recipient_domain) AS rank_of_domain FROM (\
    SELECT tenant_id, sending_domain, recipient_domain, SUM(accepted) AS accepted, SUM(delivered) AS delivered, \
    SUM(deferred) AS deferred, SUM(hard_bounce) AS hard_bounce, SUM(soft_bounce) AS soft_bounce, \
    SUM(expired) AS expired, SUM(complained) AS complained, SUM(rejected) AS rejected, SUM(suppressed) AS suppressed, \
    SUM(accepted + delivered + deferred + hard_bounce + soft_bounce + expired + complained + rejected + suppressed) \
    AS total FROM stat_aggregate WHERE daily = false AND period_start >= $1 AND period_start < $2 \
    GROUP BY tenant_id, sending_domain, recipient_domain) totals) ranked \
    GROUP BY tenant_id, sending_domain, shown_domain";
const CLEAR_ROLLED_UP_DAY: &str = "DELETE FROM stat_aggregate WHERE daily = true AND period_start = $1 \
    AND EXISTS (SELECT 1 FROM stat_aggregate WHERE daily = false AND period_start >= $1 AND period_start < $2)";
const SET_WATERMARK: &str = "INSERT INTO stat_meta (key, value) VALUES ('rollup_watermark', $1) \
    ON CONFLICT (key) DO UPDATE SET value = excluded.value";
const READ_ONLY_ROLE_IS_TOO_PRIVILEGED: &str = "SELECT EXISTS (SELECT 1 FROM (\
    SELECT tablename::text AS name, format('%I.%I', schemaname, tablename) AS path FROM pg_tables \
    WHERE schemaname = 'public' AND tablename !~ '_p[0-9]{8}$') t WHERE \
    (name = ANY($1::text[]) AND (has_table_privilege(current_user, path, 'INSERT') \
    OR has_table_privilege(current_user, path, 'UPDATE') OR has_table_privilege(current_user, path, 'DELETE') \
    OR has_table_privilege(current_user, path, 'TRUNCATE'))) \
    OR (name <> ALL($1::text[]) AND has_table_privilege(current_user, path, 'SELECT')))";

struct ExpiredRows {
    part: Part,
    table: &'static str,
    keys: &'static str,
    condition: &'static str,
}

impl ExpiredRows {
    const EVENTS: Self = Self::of_day("message_event", "day, message_id, event_id");
    const RECIPIENTS: Self = Self::of_day("message_recipient", "day, message_id, recipient");
    const MESSAGES: Self = Self::of_day("message_index", "day, message_id");
    const CONTENT: Self = Self::of_day("message_content", "day, message_id");
    const OUTBOX: Self = Self {
        part: Part::Queue,
        table: "webhook_outbox",
        keys: "id",
        condition: "finished_at IS NOT NULL AND finished_at < $1",
    };
    const WEBHOOK_ATTEMPTS: Self =
        Self { part: Part::Stats, table: "webhook_attempt", keys: "seq", condition: "at < $1" };
    const IDEMPOTENCY_KEYS: Self = Self {
        part: Part::Queue,
        table: "api_idempotency_key",
        keys: "tenant_id, idempotency_key",
        condition: "expires_at <= $1",
    };
    const HOURLY_STATISTICS: Self = Self::of_statistics("daily = false AND period_start < $1");
    const DAILY_STATISTICS: Self = Self::of_statistics("daily = true AND period_start < $1");
    const USAGE: Self = Self::of_usage("usage_snapshot", "day, tenant_id, domain_id, mailbox_id");
    const HISTORY_USAGE: Self = Self::of_usage("history_usage", "day, tenant_id, domain_id");

    const fn of_day(table: &'static str, keys: &'static str) -> Self {
        Self { part: Part::History, table, keys, condition: "day < $1" }
    }

    const fn of_usage(table: &'static str, keys: &'static str) -> Self {
        Self { part: Part::Config, table, keys, condition: "day < $1" }
    }

    const fn of_statistics(condition: &'static str) -> Self {
        Self {
            part: Part::Stats,
            table: "stat_aggregate",
            keys: "daily, period_start, tenant_id, sending_domain, recipient_domain",
            condition,
        }
    }

    fn delete(&self, cutoff: impl Into<Value<'static>>, batch: usize) -> Vec<Statement<'static>> {
        let Self { table, keys, condition, .. } = self;
        let sql =
            format!("DELETE FROM {table} WHERE ({keys}) IN (SELECT {keys} FROM {table} WHERE {condition} LIMIT $2)");
        vec![Statement::new(sql, values![cutoff.into(), batch])]
    }
}

#[derive(Default)]
struct JobResult {
    rows: u64,
    detail: Option<String>,
    dropped_partitions: usize,
}

impl JobResult {
    fn of_rows(rows: u64) -> Self {
        Self { rows, ..Self::default() }
    }

    fn explained(rows: u64, detail: impl Into<String>) -> Self {
        Self { rows, detail: Some(detail.into()), ..Self::default() }
    }
}

#[derive(Default)]
struct Run {
    reports: Vec<MaintenanceReport>,
    changed: HashSet<Part>,
}

#[derive(Default)]
struct Findings {
    warnings: Vec<String>,
    details: BTreeMap<String, String>,
}

impl Findings {
    fn warn(&mut self, warning: impl Into<String>) {
        self.warnings.push(warning.into());
    }

    fn note(&mut self, name: impl Into<String>, value: impl ToString) {
        self.details.insert(name.into(), value.to_string());
    }
}

#[derive(Clone)]
pub struct Maintenance {
    shared: Arc<Shared>,
    config: ConfigStore,
    queue: QueueStore,
    statistics: StatisticsStore,
    inbound: InboundMessageStore,
    mail: MailStore,
}

impl Maintenance {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self {
            config: ConfigStore::new(Arc::clone(&shared)),
            queue: QueueStore::new(Arc::clone(&shared)),
            statistics: StatisticsStore::new(Arc::clone(&shared)),
            inbound: InboundMessageStore::new(Arc::clone(&shared)),
            mail: MailStore::new(Arc::clone(&shared)),
            shared,
        }
    }

    pub async fn run(&self, now: OffsetDateTime) -> Result<Vec<MaintenanceReport>> {
        if self.shared.gate.is_closed() {
            return Ok(Vec::new());
        }

        let now = instants::normalize(now);
        let mut run = Run::default();
        self.statistics.flush().await?;
        self.clean_history(&mut run, now).await?;
        self.clean_counters(&mut run, now).await?;
        self.job(&mut run, "inbound_retention", Part::Queue, self.clean_inbound(now)).await?;
        self.job(&mut run, "mail.retention", Part::Mail, async {
            self.mail.remove_expired(now).await.map(JobResult::of_rows)
        })
        .await?;
        match self.shared.database.as_sqlite() {
            Some(files) => {
                self.job(&mut run, "queue.reconcile", Part::Queue, async {
                    let detail = "finishes interrupted retained-raw hand-overs between queue.db and history.db";
                    Ok(JobResult::explained(self.queue.reconcile_spool().await?, detail))
                })
                .await?;
                self.tidy_files(&mut run, files).await?;
            }
            None => {
                self.job(&mut run, "queue.leases", Part::Queue, async {
                    let released = self.queue.release_expired_leases(now).await?;
                    Ok(JobResult::explained(released, "clears expired lease owners"))
                })
                .await?;
            }
        }

        Ok(run.reports)
    }

    pub async fn health(&self) -> Result<StorageHealth> {
        let mut findings = Findings::default();
        findings.note("history_mode", format!("{:?}", self.shared.options.history.mode));
        let is_ready = match (self.shared.database.as_sqlite(), self.shared.database.as_postgres()) {
            (Some(files), _) => {
                self.examine_files(files, &mut findings);
                true
            }
            (None, Some(pools)) => self.examine_postgres(pools, &mut findings).await?,
            (None, None) => false,
        };
        for setting in self.shared.options.unlimited_retention_settings() {
            findings.warn(format!("retention_unlimited:{setting}"));
        }

        Ok(StorageHealth { is_ready, warnings: findings.warnings, details: findings.details })
    }

    pub async fn back_up(&self, directory: &Path) -> Result<Option<PathBuf>> {
        let Some(files) = self.shared.database.as_sqlite() else {
            return Ok(None);
        };
        let stamp = self
            .shared
            .clock
            .now()
            .format(format_description!("[year][month][day]T[hour][minute][second][subsecond digits:3]Z"))
            .map_err(|error| StorageError::failed("The time cannot be written.").caused_by(error))?;
        let target = directory.join(format!("eggmail-backup-{stamp}"));
        let on_disk: Vec<SqliteFile> =
            files.opened().iter().map(|open| open.file.clone()).filter(|file| !file.is_memory()).collect();
        tokio::task::spawn_blocking(move || copy_files(&on_disk, &target).map(|()| Some(target)))
            .await
            .unwrap_or_else(|error| Err(StorageError::failed("The backup stopped unexpectedly.").caused_by(error)))
    }

    async fn job(
        &self,
        run: &mut Run,
        name: &'static str,
        part: Part,
        work: impl Future<Output = Result<JobResult>> + Send,
    ) -> Result<JobResult> {
        let started = self.shared.clock.monotonic();
        let lock = match self.shared.database.as_postgres() {
            None => None,
            Some(pools) => match lock_job(pools, name).await? {
                Some(session) => Some(session),
                None => {
                    let detail = Some("skipped: another node is running this job".to_owned());
                    let duration = self.shared.clock.elapsed_since(started);
                    run.reports.push(MaintenanceReport { job: name, duration, rows: 0, detail });
                    return Ok(JobResult::default());
                }
            },
        };
        let result = work.await;
        if let Some(mut session) = lock {
            pools::end(&mut session, Ok(())).await?;
        }

        let result = result?;
        if result.rows > 0 {
            run.changed.insert(part);
        }

        run.reports.push(MaintenanceReport {
            job: name,
            duration: self.shared.clock.elapsed_since(started),
            rows: result.rows,
            detail: result.detail.clone(),
        });
        Ok(result)
    }

    async fn clean_history(&self, run: &mut Run, now: OffsetDateTime) -> Result<()> {
        if !self.shared.options.records_history() {
            for job in ["retention.metadata", "retention.content"] {
                let detail = Some(NO_HISTORY.to_owned());
                run.reports.push(MaintenanceReport { job, duration: Duration::ZERO, rows: 0, detail });
            }

            return Ok(());
        }

        if let Some(pools) = self.shared.database.as_postgres() {
            self.job(run, "partitions.create", Part::History, async {
                let days_ahead = self.shared.options.postgres.partitions_ahead_days.max(1);
                let today = instants::day_number(now);
                let created = pools.create_partitions(today - 1, today + i64::from(days_ahead)).await?;
                Ok(JobResult::explained(created as u64, format!("day partitions for {days_ahead} days ahead")))
            })
            .await?;
        }

        let metadata_cutoff = periods::day_cutoff(now, self.shared.options.retention.metadata_days);
        let content_cutoff = periods::day_cutoff(now, self.shared.options.content.retention_days);
        let metadata = self.job(run, "retention.metadata", Part::History, self.clean_metadata(metadata_cutoff)).await?;
        let content =
            self.job(run, "retention.content", Part::History, self.clean_content(content_cutoff, now)).await?;
        if let Some(pools) = self.shared.database.as_postgres() {
            let has_dropped = metadata.dropped_partitions + content.dropped_partitions > 0;
            self.job(run, "analyze.history", Part::History, analyze_history(pools, has_dropped)).await?;
        }

        Ok(())
    }

    async fn clean_metadata(&self, cutoff_day: Option<i64>) -> Result<JobResult> {
        let Some(cutoff_day) = cutoff_day else {
            return Ok(JobResult::explained(0, UNLIMITED));
        };
        if let Some(pools) = self.shared.database.as_postgres() {
            return drop_partitions(pools, &partitions::METADATA_TABLES, cutoff_day).await;
        }

        let mut rows = 0;
        for expired in [ExpiredRows::EVENTS, ExpiredRows::RECIPIENTS, ExpiredRows::MESSAGES] {
            rows += self.delete_expired(&expired, cutoff_day).await?;
        }

        Ok(JobResult::of_rows(rows))
    }

    async fn clean_content(&self, cutoff_day: Option<i64>, now: OffsetDateTime) -> Result<JobResult> {
        let Some(cutoff_day) = cutoff_day else {
            return Ok(JobResult::explained(0, UNLIMITED));
        };
        let delete_after = self.shared.delete_objects_after(now);
        if let Some(pools) = self.shared.database.as_postgres() {
            let freed = object_bodies::schedule_deletions(BodyKind::Retained, delete_after, |sql| {
                sql.push("day < ").bind(cutoff_day);
            });
            self.shared
                .database
                .write(Part::History, freed, |session, freed| Box::pin(session.execute(&freed.sql, &freed.parameters)))
                .await?;
            return drop_partitions(pools, &partitions::CONTENT_TABLES, cutoff_day).await;
        }

        let batch = self.batch_size();
        let delete_raw = "DELETE FROM message_raw_retained WHERE (day, message_id) IN (SELECT day, message_id \
            FROM message_raw_retained WHERE day < $1 ORDER BY day, message_id LIMIT $2)";
        let raw = vec![
            object_bodies::schedule_deletions(BodyKind::Retained, delete_after, |sql| {
                sql.push("(day, message_id) IN (SELECT day, message_id FROM message_raw_retained WHERE day < ")
                    .bind(cutoff_day)
                    .push(" ORDER BY day, message_id LIMIT ")
                    .bind(batch)
                    .push(")");
            }),
            Statement::new(delete_raw, values![cutoff_day, batch]),
        ];
        let content = self.delete_expired(&ExpiredRows::CONTENT, cutoff_day).await?;
        Ok(JobResult::of_rows(content + self.delete_in_batches(Part::History, raw).await?))
    }

    async fn clean_counters(&self, run: &mut Run, now: OffsetDateTime) -> Result<()> {
        let retention = &self.shared.options.retention;
        let outbox = periods::instant_cutoff(now, retention.webhook_outbox_days);
        let attempts = periods::instant_cutoff(now, retention.webhook_attempt_log_days);
        let hourly = periods::period_cutoff(now, retention.stats_hourly_days);
        let daily = periods::period_cutoff(now, retention.stats_daily_days);
        self.job(run, "retention.webhook_outbox", Part::Queue, self.clean_before(&ExpiredRows::OUTBOX, outbox)).await?;
        let attempt_log = self.clean_before(&ExpiredRows::WEBHOOK_ATTEMPTS, attempts);
        self.job(run, "retention.webhook_attempts", Part::Stats, attempt_log).await?;
        self.job(run, "stats.rollup", Part::Stats, self.roll_up(now)).await?;
        self.job(run, "stats.retention", Part::Stats, async {
            let hours = self.clean_before(&ExpiredRows::HOURLY_STATISTICS, hourly).await?;
            let days = self.clean_before(&ExpiredRows::DAILY_STATISTICS, daily).await?;
            Ok(JobResult::of_rows(hours.rows + days.rows))
        })
        .await?;
        self.job(run, "retention.usage", Part::Config, self.clean_usage(now)).await?;
        let keys = self.clean_before(&ExpiredRows::IDEMPOTENCY_KEYS, Some(now));
        self.job(run, "idempotency.expired", Part::Queue, keys).await?;
        Ok(())
    }

    async fn clean_usage(&self, now: OffsetDateTime) -> Result<JobResult> {
        let counted = Some(self.shared.options.first_day_with_content(now));
        let reported = periods::day_cutoff(now, self.shared.options.retention.usage_days);
        let mut rows = 0;
        for (expired, cutoff) in [(ExpiredRows::HISTORY_USAGE, counted), (ExpiredRows::USAGE, reported)] {
            if let Some(cutoff) = cutoff {
                rows += self.delete_expired(&expired, cutoff).await?;
            }
        }

        Ok(JobResult { detail: reported.is_none().then(|| UNLIMITED.to_owned()), ..JobResult::of_rows(rows) })
    }

    async fn clean_before(&self, expired: &ExpiredRows, cutoff: Option<OffsetDateTime>) -> Result<JobResult> {
        match cutoff {
            Some(cutoff) => self.delete_expired(expired, cutoff).await.map(JobResult::of_rows),
            None => Ok(JobResult::explained(0, UNLIMITED)),
        }
    }

    async fn clean_inbound(&self, now: OffsetDateTime) -> Result<JobResult> {
        let days_by_domain = self.config.inbound_retention_by_domain().await?;
        let rows = self.inbound.remove_expired(&days_by_domain, now, self.batch_size(), self.batch_pause()).await?;
        let is_unlimited = self.shared.options.inbound.retention_days == 0;
        Ok(JobResult {
            detail: is_unlimited.then(|| "server default unlimited".to_owned()),
            ..JobResult::of_rows(rows)
        })
    }

    async fn roll_up(&self, now: OffsetDateTime) -> Result<JobResult> {
        let (watermark, first_hour) = self
            .shared
            .database
            .write(Part::Stats, (), |session, ()| {
                Box::pin(async move {
                    let watermark = "SELECT value FROM stat_meta WHERE key = 'rollup_watermark'";
                    let first_hour = "SELECT MIN(period_start) FROM stat_aggregate WHERE daily = false";
                    let watermark = session.record(watermark, &[], Row::int).await?;
                    Ok((watermark, session.record(first_hour, &[], Row::opt_time).await?.flatten()))
                })
            })
            .await?;
        let (first, last) = periods::days_to_roll_up(now, watermark, first_hour.map(instants::day_number));
        if last < first {
            return Ok(JobResult::default());
        }

        let shown_domains = self.shared.options.retention.recipient_domain_top_n_daily;
        let mut rows = 0;
        for day in first..=last {
            let (start, end) = (instants::day_start(day), instants::day_start(day + 1));
            let statements = vec![
                Statement::new(CLEAR_ROLLED_UP_DAY, values![start, end]),
                Statement::new(ROLL_UP, values![start, end, shown_domains]),
            ];
            rows += self.change(Part::Stats, statements).await?;
        }

        self.change(Part::Stats, vec![Statement::new(SET_WATERMARK, values![last])]).await?;
        Ok(JobResult::of_rows(rows))
    }

    async fn delete_expired(&self, expired: &ExpiredRows, cutoff: impl Into<Value<'static>>) -> Result<u64> {
        self.delete_in_batches(expired.part, expired.delete(cutoff, self.batch_size())).await
    }

    async fn delete_in_batches(&self, part: Part, statements: Vec<Statement<'static>>) -> Result<u64> {
        let batch = self.batch_size() as u64;
        let mut total = 0;
        loop {
            let deleted = self.change(part, statements.clone()).await?;
            total += deleted;
            if deleted < batch {
                return Ok(total);
            }

            tokio::time::sleep(self.batch_pause()).await;
        }
    }

    async fn change(&self, part: Part, statements: Vec<Statement<'static>>) -> Result<u64> {
        self.shared
            .database
            .write(part, statements, |session, statements| {
                Box::pin(async move {
                    let changed = session.finish(statements).await?;
                    Ok(changed.last().copied().unwrap_or(0))
                })
            })
            .await
    }

    fn batch_size(&self) -> usize {
        match self.shared.dialect() {
            Dialect::Sqlite => self.shared.options.sqlite.retention_delete_batch_size.max(1),
            Dialect::Postgres => self.shared.options.postgres.retention_delete_batch_size.max(1),
        }
    }

    fn batch_pause(&self) -> Duration {
        match self.shared.dialect() {
            Dialect::Sqlite => self.shared.options.sqlite.retention_delete_pause,
            Dialect::Postgres => self.shared.options.postgres.retention_delete_pause,
        }
    }

    async fn tidy_files(&self, run: &mut Run, files: &SqliteFiles) -> Result<()> {
        let started = self.shared.clock.monotonic();
        let mut freed_pages = 0;
        for open in files.opened().iter().filter(|open| !open.file.is_memory()) {
            let part = open.file.part;
            if run.changed.contains(&part) {
                freed_pages += files.run_alone(part, (), |session, ()| Box::pin(return_free_pages(session))).await?;
            }

            files.run_alone(part, (), |session, ()| Box::pin(checkpoint(session, "PASSIVE"))).await?;
        }

        run.reports.push(MaintenanceReport {
            job: "vacuum.incremental",
            duration: self.shared.clock.elapsed_since(started),
            rows: freed_pages,
            detail: None,
        });
        let started = self.shared.clock.monotonic();
        let mut written_pages = 0;
        for open in files.opened().iter().filter(|open| !open.file.is_memory() && open.writer.waiting() == 0) {
            written_pages +=
                files.run_alone(open.file.part, (), |session, ()| Box::pin(checkpoint(session, "TRUNCATE"))).await?;
        }

        run.reports.push(MaintenanceReport {
            job: "wal.checkpoint",
            duration: self.shared.clock.elapsed_since(started),
            rows: written_pages,
            detail: Some("PASSIVE after batches, TRUNCATE when idle".to_owned()),
        });
        Ok(())
    }

    fn examine_files(&self, files: &SqliteFiles, findings: &mut Findings) {
        let sqlite = &self.shared.options.sqlite;
        findings.note("backend", "sqlite");
        findings.note("data_directory", sqlite.data_directory.display());
        findings.note("queue_persistence", format!("{:?}", sqlite.queue_persistence));
        for open in files.opened() {
            let (file, name) = (&open.file, open.file.part.name());
            let sync = if file.is_memory() { "memory".to_owned() } else { format!("{:?}", file.sync) };
            let totals = open.writer.activity().totals();
            let last_commit = open.writer.activity().last_commit().unwrap_or_default();
            findings.note(format!("sync_mode.{name}"), sync);
            findings.note(format!("wal_bytes.{name}"), file.log_size());
            findings.note(format!("writer.{name}.batches"), totals.batches);
            findings.note(format!("writer.{name}.commands"), totals.commands);
            findings.note(format!("writer.{name}.max_batch"), totals.largest_batch);
            findings.note(format!("writer.{name}.queue_depth"), open.writer.waiting());
            findings
                .note(format!("writer.{name}.last_commit_ms"), format!("{:.3}", last_commit.as_secs_f64() * 1000.0));
            if file.part == Part::Queue && file.is_memory() {
                findings.warn("queue_persistence_memory");
            }
        }

        let without_sync = files.without_sync();
        if !without_sync.is_empty() {
            findings.warn("sqlite_sync_off");
            findings.note("sqlite_sync_off.files", without_sync.join(","));
        }

        for quarantined in files.quarantined() {
            let file = &quarantined.file;
            findings.warn(format!("sqlite_quarantined:{file}"));
            findings.note(
                format!("quarantine.{file}"),
                format!("{} ({})", quarantined.directory.display(), quarantined.problem),
            );
        }
    }

    async fn examine_postgres(&self, pools: &PostgresPools, findings: &mut Findings) -> Result<bool> {
        let role = |role: &Option<String>| role.clone().unwrap_or_default();
        findings.note("backend", "postgres");
        findings.note("role_split", !pools.roles.is_single);
        findings.note("runtime_role", role(&pools.roles.runtime));
        findings.note("owner_role", role(&pools.roles.owner));
        findings.note("read_only_role", role(&pools.roles.read_only));
        findings.note("schema_version_expected", schema::VERSION);
        let is_ready = match self.examine_schema(pools, findings).await {
            Ok(is_ready) => is_ready,
            Err(error) if error.is_unavailable() => {
                findings.warn("postgres_unavailable");
                findings.note("error", &error);
                false
            }
            Err(error) => return Err(error),
        };
        if is_ready {
            match has_too_many_privileges(pools).await {
                Ok(false) => {}
                Ok(true) => {
                    findings.warn("postgres_read_only_role_too_privileged");
                    findings.note(
                        "read_only_error",
                        "The read-only role can write a history table or read a table that is not one of the history \
                         and statistics tables (secrets, queue, configuration).",
                    );
                }
                Err(error) => {
                    findings.warn("postgres_read_only_unavailable");
                    findings.note("read_only_error", &error);
                }
            }
        }

        if pools.roles.is_single {
            findings.warn("postgres_single_role");
        }

        Ok(is_ready)
    }

    async fn examine_schema(&self, pools: &PostgresPools, findings: &mut Findings) -> Result<bool> {
        let mut session = pools.as_runtime().await?;
        let server = "SELECT current_setting('server_version'), pg_is_in_recovery()";
        let read = |row: &mut Row| Ok((row.text()?, row.flag()?));
        let (server_version, is_replica) = session.record(server, &[], read).await?.unwrap_or_default();
        let version = migration::schema_version(&mut session).await?;
        drop(session);
        findings.note("server_version", server_version);
        findings.note("schema_version", version);
        if is_replica {
            findings.warn("postgres_read_only_replica");
        }

        if version != schema::VERSION {
            findings.warn("postgres_schema_version_mismatch");
            return Ok(false);
        }

        if self.shared.options.records_history() {
            let existing = pools.list_partitions().await?;
            let today = instants::day_number(self.shared.clock.now());
            findings.note("partitions", existing.len());
            for table in partitions::TABLES {
                if !existing.iter().any(|partition| partition.table == table && partition.day == today) {
                    findings.warn(format!("postgres_partition_missing:{table}"));
                }
            }
        }

        Ok(true)
    }
}

async fn lock_job(pools: &PostgresPools, name: &str) -> Result<Option<Session>> {
    let mut session = pools.as_owner_together().await?;
    let key = values![advisory_locks::of_job(name)];
    let is_locked = session.record("SELECT pg_try_advisory_xact_lock($1)", &key, Row::flag).await?;
    if is_locked == Some(true) {
        if let Some(session) = session.as_postgres() {
            session.release_snapshot().await?;
        }

        return Ok(Some(session));
    }

    pools::end(&mut session, Ok(())).await.map(|()| None)
}

async fn drop_partitions(pools: &PostgresPools, tables: &[&str], cutoff_day: i64) -> Result<JobResult> {
    let dropped = pools.drop_partitions(tables, cutoff_day).await?;
    Ok(JobResult {
        rows: u64::try_from(dropped.rows).unwrap_or(0),
        detail: Some(format!("{} partitions detached and dropped", dropped.partitions)),
        dropped_partitions: dropped.partitions,
    })
}

async fn analyze_history(pools: &PostgresPools, has_dropped: bool) -> Result<JobResult> {
    if !has_dropped {
        return Ok(JobResult::explained(0, "no partitions dropped this run"));
    }

    let mut session = pools.as_owner().await?;
    for table in partitions::TABLES {
        session.run_script(&format!("ANALYZE {table}")).await?;
    }

    Ok(JobResult::explained(partitions::TABLES.len() as u64, "ANALYZE of the partitioned parents"))
}

async fn has_too_many_privileges(pools: &PostgresPools) -> Result<bool> {
    let Some(mut session) = pools.as_reader().await? else {
        return Ok(false);
    };
    let tables = [Value::list(migration::READ_ONLY_TABLES)];
    let is_too_privileged = session.record(READ_ONLY_ROLE_IS_TOO_PRIVILEGED, &tables, Row::flag).await?;
    Ok(is_too_privileged.unwrap_or(false))
}

async fn return_free_pages(session: &mut Session) -> Result<u64> {
    let free = session.record("PRAGMA freelist_count", &[], Row::int).await?.unwrap_or(0);
    if free > 0 {
        session.query("PRAGMA incremental_vacuum", &[]).await?;
    }

    Ok(u64::try_from(free).unwrap_or(0))
}

async fn checkpoint(session: &mut Session, mode: &str) -> Result<u64> {
    let read = |row: &mut Row| Ok((row.int()?, row.int()?, row.int()?));
    let result = session.record(&format!("PRAGMA wal_checkpoint({mode})"), &[], read).await?;
    Ok(match result {
        Some((0, _, written)) => u64::try_from(written).unwrap_or(0),
        _ => 0,
    })
}

fn copy_files(files: &[SqliteFile], target: &Path) -> Result<()> {
    let mut unfinished = target.as_os_str().to_owned();
    unfinished.push(".partial");
    let unfinished = PathBuf::from(unfinished);
    let copied = copy_into(files, &unfinished, target);
    if copied.is_err() {
        let _ = fs::remove_dir_all(&unfinished);
    }

    copied
}

fn copy_into(files: &[SqliteFile], unfinished: &Path, target: &Path) -> Result<()> {
    let name_failure = |error: std::io::Error| {
        StorageError::unavailable(format!("The backup {} cannot be written: {error}", target.display()))
            .caused_by(error)
    };
    if unfinished.exists() {
        fs::remove_dir_all(unfinished).map_err(name_failure)?;
    }

    fs::create_dir_all(unfinished).map_err(name_failure)?;
    for file in files {
        let copy = unfinished.join(file.name());
        let copy = copy.to_str().ok_or_else(|| StorageError::invalid_input("The backup path is not valid UTF-8."))?;
        let mut session = file.open_for_reading()?;
        session.run_script("PRAGMA query_only=OFF")?;
        session.execute("VACUUM INTO $1", &values![copy])?;
    }

    fs::rename(unfinished, target).map_err(name_failure)
}
