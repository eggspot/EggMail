use std::sync::Arc;

use time::OffsetDateTime;
use uuid::Uuid;

use super::shared::Shared;
use crate::engine::{Dialect, Part, Row, Session, SqlBuilder, Statement, Value, values};
use crate::error::Result;
use crate::records::{RecentEvent, STAT_COUNTERS, StatCounter, StatCounts, StatKey, StatPeriod, StatRow};
use crate::rules::statistics::{StatDelta, StatSeries, StatsBucketer};

const ROWS_AT_ONCE: usize = 2000;

const ADD_COUNTS: &str = "INSERT INTO stat_aggregate (daily, period_start, tenant_id, sending_domain, \
    recipient_domain, accepted, delivered, deferred, hard_bounce, soft_bounce, expired, complained, rejected, \
    suppressed) VALUES (false, $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13) \
    ON CONFLICT (daily, period_start, tenant_id, sending_domain, recipient_domain) DO UPDATE SET \
    accepted = stat_aggregate.accepted + excluded.accepted, delivered = stat_aggregate.delivered + excluded.delivered, \
    deferred = stat_aggregate.deferred + excluded.deferred, \
    hard_bounce = stat_aggregate.hard_bounce + excluded.hard_bounce, \
    soft_bounce = stat_aggregate.soft_bounce + excluded.soft_bounce, \
    expired = stat_aggregate.expired + excluded.expired, \
    complained = stat_aggregate.complained + excluded.complained, \
    rejected = stat_aggregate.rejected + excluded.rejected, \
    suppressed = stat_aggregate.suppressed + excluded.suppressed";
const INSERT_RECENT: &str =
    "INSERT INTO recent_event (at, tenant_id, event_type, recipient_domain, detail) VALUES ($1, $2, $3, $4, $5)";
const TRIM_RECENT: &str = "DELETE FROM recent_event WHERE seq <= (SELECT MAX(seq) FROM recent_event) - $1";

#[derive(Clone)]
pub struct StatisticsStore {
    shared: Arc<Shared>,
}

impl StatisticsStore {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    pub fn add(&self, key: StatKey, counter: StatCounter, count: i64) {
        self.shared.counters.add(key, counter, count);
    }

    pub async fn flush(&self) -> Result<()> {
        let mut known_series = self.shared.known_series.lock().await;
        let deltas = self.shared.counters.drain(self.shared.clock.now());
        let recent = self.shared.counters.drain_recent();
        if deltas.is_empty() && recent.is_empty() {
            return Ok(());
        }

        let written = self.write(&mut known_series, &deltas, &recent).await;
        if written.is_err() {
            known_series.reset();
            self.shared.counters.restore(deltas);
            self.shared.counters.restore_recent(recent);
        }

        written
    }

    pub async fn query(
        &self,
        tenant_id: Option<Uuid>,
        from: OffsetDateTime,
        to: OffsetDateTime,
        period: StatPeriod,
    ) -> Result<Vec<StatRow>> {
        self.shared
            .database
            .read(Part::Stats, (tenant_id, from, to, period), |session, (tenant_id, from, to, period)| {
                Box::pin(async move {
                    let mut query = SqlBuilder::new(
                        "SELECT period_start, tenant_id, sending_domain, recipient_domain, accepted, delivered, \
                         deferred, hard_bounce, soft_bounce, expired, complained, rejected, suppressed \
                         FROM stat_aggregate WHERE daily = ",
                    );
                    query
                        .bind(*period == StatPeriod::Day)
                        .and("period_start >= ", *from)
                        .and("period_start < ", *to)
                        .and_if("tenant_id = ", *tenant_id)
                        .push(" ORDER BY period_start, tenant_id, sending_domain, recipient_domain");
                    session.records(query.sql(), query.parameters(), |row| read_row(row, *period)).await
                })
            })
            .await
    }

    pub async fn recent_events(&self, tenant_id: Option<Uuid>, max: usize) -> Result<Vec<RecentEvent>> {
        self.shared
            .database
            .read(Part::Stats, (tenant_id, max), |session, (tenant_id, max)| {
                Box::pin(async move {
                    let mut query = SqlBuilder::new(
                        "SELECT at, tenant_id, event_type, recipient_domain, detail FROM recent_event WHERE true",
                    );
                    query.and_if("tenant_id = ", *tenant_id).push(" ORDER BY seq DESC LIMIT ").bind(*max);
                    session.records(query.sql(), query.parameters(), read_recent).await
                })
            })
            .await
    }

    async fn write(
        &self,
        known_series: &mut StatsBucketer,
        deltas: &[StatDelta],
        recent: &[RecentEvent],
    ) -> Result<()> {
        if self.shared.dialect() == Dialect::Postgres {
            known_series.reset();
        }

        for hour_start in known_series.unknown_hours(deltas) {
            let existing = self
                .shared
                .database
                .write(Part::Stats, hour_start, |session, hour_start| Box::pin(series_of(session, *hour_start)))
                .await?;
            known_series.learn_hour(hour_start, existing);
        }

        let mut counts = known_series.apply(deltas.to_vec());
        counts.sort_by(|a, b| order_of(&a.key).cmp(&order_of(&b.key)));
        let flush = Flush { counts, recent: recent.to_vec(), capacity: self.shared.options.history.recent_events };
        self.shared.database.write(Part::Stats, flush, |session, flush| Box::pin(flush.write(session))).await
    }
}

struct Flush {
    counts: Vec<StatDelta>,
    recent: Vec<RecentEvent>,
    capacity: usize,
}

impl Flush {
    async fn write(&self, session: &mut Session) -> Result<()> {
        for rows in self.counts.chunks(ROWS_AT_ONCE) {
            let statements: Vec<Statement<'_>> = rows.iter().map(add_counts).collect();
            session.execute_all(&statements).await?;
        }

        if self.capacity == 0 || self.recent.is_empty() {
            return Ok(());
        }

        let mut statements: Vec<Statement<'_>> = self
            .recent
            .iter()
            .map(|event| {
                let RecentEvent { at, tenant_id, event_type, recipient_domain, detail } = event;
                Statement::new(INSERT_RECENT, values![*at, *tenant_id, event_type, recipient_domain, detail])
            })
            .collect();
        statements.push(Statement::new(TRIM_RECENT, values![self.capacity]));
        session.finish(&statements).await.map(drop)
    }
}

fn add_counts(delta: &StatDelta) -> Statement<'_> {
    let StatKey { hour_start, tenant_id, sending_domain, recipient_domain } = &delta.key;
    let mut parameters = Vec::with_capacity(4 + STAT_COUNTERS);
    parameters.extend(values![*hour_start, *tenant_id, sending_domain, recipient_domain]);
    parameters.extend(values_of(&delta.counts));
    Statement::new(ADD_COUNTS, parameters)
}

fn values_of(counts: &StatCounts) -> impl Iterator<Item = Value<'static>> {
    counts.as_array().map(Value::from).into_iter()
}

fn order_of(key: &StatKey) -> (OffsetDateTime, Uuid, &str, &str) {
    (key.hour_start, key.tenant_id, &key.sending_domain, &key.recipient_domain)
}

async fn series_of(session: &mut Session, hour_start: OffsetDateTime) -> Result<Vec<StatSeries>> {
    let sql = "SELECT tenant_id, sending_domain, recipient_domain FROM stat_aggregate \
        WHERE daily = false AND period_start = $1";
    let read = |row: &mut Row| {
        Ok(StatSeries { tenant_id: row.id()?, sending_domain: row.text()?, recipient_domain: row.text()? })
    };
    session.records(sql, &values![hour_start], read).await
}

fn read_row(row: &mut Row, period: StatPeriod) -> Result<StatRow> {
    let (period_start, tenant_id) = (row.time()?, row.id()?);
    let (sending_domain, recipient_domain) = (row.text()?, row.text()?);
    let mut counts = [0; STAT_COUNTERS];
    for count in &mut counts {
        *count = row.int()?;
    }

    Ok(StatRow { period_start, period, tenant_id, sending_domain, recipient_domain, counts: StatCounts::new(counts) })
}

fn read_recent(row: &mut Row) -> Result<RecentEvent> {
    Ok(RecentEvent {
        at: row.time()?,
        tenant_id: row.id()?,
        event_type: row.text()?,
        recipient_domain: row.text()?,
        detail: row.opt_text()?,
    })
}
