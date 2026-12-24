mod fair_claim;

use std::sync::{Arc, Mutex};
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::{LogLevel, ids};
use time::OffsetDateTime;
use uuid::Uuid;

use super::history::{self, AcceptedHistory, AttemptHistory, RetainedRaw};
use super::shared::Shared;
use super::stored::{self, Stored as _};
use super::webhooks::{self, WebhookTarget};
use crate::engine::{Dialect, Part, Row, Session, SqlBuilder, Statement, Value, Work, values};
use crate::error::{Result, StorageError, StorageErrorKind};
use crate::records::{
    AcceptedMessage, CancelResult, ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, IdempotencyKey, IntakeResult,
    MessageSource, QueueStatistics, SentMailOutcome, SentMailState, StatCounter, StatKey, Suppression,
    UsedIdempotencyKey,
};
use crate::rules::attempt_plan::{self, AttemptPlan, QueueChange, QueuedDelivery};
use crate::rules::cancel_plan::{CancelEvents, CancelHold, CancelPlan, WaitingDelivery};
use crate::{instants, text};

const EXPIRED_CLAIM_LEASE: Duration = Duration::from_mins(5);
const ATTEMPTS_WHEN_A_PARTITION_IS_MISSING: usize = 3;
const ATTEMPTS_TO_RESERVE_A_KEY: usize = 3;
const RECONCILED_AT_ONCE: i64 = 1000;

const RESERVE_KEY: &str = "INSERT INTO api_idempotency_key (tenant_id, idempotency_key, message_id, created_at, \
    expires_at, fingerprint) VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (tenant_id, idempotency_key) DO UPDATE SET \
    message_id = excluded.message_id, created_at = excluded.created_at, expires_at = excluded.expires_at, \
    fingerprint = excluded.fingerprint WHERE api_idempotency_key.expires_at <= $4";
const INSERT_SPOOL: &str = "INSERT INTO message_spool (message_id, tenant_id, raw, size, pending_recipients, \
    retain_raw, awaiting_retention, received_at) VALUES ($1, $2, $3, $4, $5, $6, false, $7)";
const INSERT_DELIVERY: &str = "INSERT INTO delivery_queue (id, message_id, tenant_id, envelope_from, recipient, \
    recipient_domain, sending_domain, source, attempt, due_at, created_at, expires_at, lease_owner, lease_until, \
    last_error, possible_duplicate, headers_utf8) \
    VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 0, $9, $9, $10, NULL, $11, NULL, false, $12)";
const CLAIM_COLUMNS: &str = "id, message_id, tenant_id, envelope_from, recipient, recipient_domain, attempt, \
    created_at, expires_at, lease_until, last_error, possible_duplicate, sending_domain, source, headers_utf8, due_at";
const INSERT_SENT_MAIL_OUTCOME: &str = "INSERT INTO sent_mail_outcome (id, message_id, tenant_id, sender, recipient, \
    state, smtp_code, enhanced_code, message, mx_host, at) \
    SELECT $2, message_id, tenant_id, envelope_from, recipient, $3, $4, $5, $6, $7, $8 FROM delivery_queue \
    WHERE id = $1";
const COUNT_DOWN_SPOOL: &str = "UPDATE message_spool SET pending_recipients = pending_recipients - 1 \
    WHERE message_id = $1 RETURNING pending_recipients, retain_raw";

#[derive(Clone)]
pub struct QueueStore {
    shared: Arc<Shared>,
    last_tenant: Arc<Mutex<Option<Uuid>>>,
}

impl QueueStore {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared, last_tenant: Arc::default() }
    }

    pub async fn accept(&self, mut message: AcceptedMessage) -> Result<IntakeResult> {
        if message.recipients.is_empty() {
            return Err(StorageError::invalid_input("A message needs at least one recipient."));
        }

        if message.message_id.get_version_num() != 7 {
            return Err(StorageError::invalid_input("A message id must be a version 7 UUID: its time is its day."));
        }

        self.shared.gate.require_open()?;
        let now = self.shared.clock.now();
        let history = AcceptedHistory::take_from(&mut message, &self.shared, now);
        if let (Some(history), Some(pools)) = (&history, self.shared.database.as_postgres()) {
            pools.ensure_day(history.day()).await?;
        }

        let message_id = message.message_id;
        let key_lifetime = self.shared.options.queue.idempotency_key_lifetime;
        let intake = Arc::new(Intake { message, history, now, key_lifetime });
        let result = self
            .write_with_history(HistoryOf::Message(message_id), &intake, |session, intake| {
                Box::pin(intake.write(session))
            })
            .await?;
        if result.is_accepted() {
            if self.shared.dialect() == Dialect::Sqlite && intake.history.is_some() {
                self.record_accepted(&intake).await;
            }

            self.count_accepted(&intake.message);
        }

        Ok(result)
    }

    pub async fn used_idempotency_key(&self, tenant_id: Uuid, key: &str) -> Result<Option<UsedIdempotencyKey>> {
        let input = (tenant_id, key.to_owned(), self.shared.clock.now());
        self.shared
            .database
            .read(Part::Queue, input, |session, (tenant_id, key, now)| {
                Box::pin(async move {
                    let sql = "SELECT message_id, fingerprint FROM api_idempotency_key \
                        WHERE tenant_id = $1 AND idempotency_key = $2 AND expires_at > $3";
                    let read =
                        |row: &mut Row| Ok(UsedIdempotencyKey { message_id: row.id()?, fingerprint: row.opt_text()? });
                    session.record(sql, &values![*tenant_id, &*key, *now], read).await
                })
            })
            .await
    }

    pub async fn claim(
        &self,
        owner: &str,
        max: usize,
        now: OffsetDateTime,
        lease: Duration,
    ) -> Result<Vec<ClaimedDelivery>> {
        let due = "due_at <= $3 AND lease_until <= $3 AND expires_at > $3 ORDER BY due_at, id";
        self.claim_where(due, owner, max, now, now + lease).await
    }

    pub async fn claim_expired(&self, owner: &str, max: usize, now: OffsetDateTime) -> Result<Vec<ClaimedDelivery>> {
        let expired = "expires_at <= $3 AND lease_until <= $3 ORDER BY expires_at, id";
        self.claim_where(expired, owner, max, now, now + EXPIRED_CLAIM_LEASE).await
    }

    pub async fn raw(&self, message_id: Uuid) -> Result<Option<Bytes>> {
        self.shared
            .database
            .read(Part::Queue, message_id, |session, message_id| {
                Box::pin(async move {
                    let sql = "SELECT raw FROM message_spool WHERE message_id = $1";
                    session.record(sql, &values![*message_id], |row| Ok(Bytes::from(row.bytes()?))).await
                })
            })
            .await
    }

    pub async fn record_attempt(&self, attempt: DeliveryAttempt) -> Result<()> {
        if self.shared.dialect() == Dialect::Sqlite && attempt.suppress.is_some() {
            let Some(delivery) = self.waiting_delivery(attempt.delivery_id).await? else {
                return Ok(());
            };
            if let Some(suppression) = suppression_of(&attempt, &delivery) {
                self.shared
                    .database
                    .write(Part::Config, suppression, |session, suppression| {
                        Box::pin(stored::upsert(session, suppression))
                    })
                    .await?;
            }
        }

        let targets = self.targets_for(!attempt.webhook_events.is_empty()).await?;
        let at = attempt.at;
        let settlement = Settlement { shared: Arc::clone(&self.shared), targets, now: self.shared.clock.now() };
        let input = Arc::new((settlement, attempt));
        let settled = self
            .write_with_history(HistoryOf::Delivery(input.1.delivery_id), &input, |session, input| {
                Box::pin(async move {
                    let (settlement, attempt) = &**input;
                    match find_delivery(session, attempt.delivery_id, true).await? {
                        Some(delivery) => settlement.settle(session, delivery, attempt, true).await.map(Some),
                        None => Ok(None),
                    }
                })
            })
            .await?;
        match settled {
            Some(settled) => self.complete(settled, at).await,
            None => Ok(()),
        }
    }

    pub async fn cancel(
        &self,
        tenant_id: Uuid,
        message_id: Uuid,
        recipients: Option<&[String]>,
        now: OffsetDateTime,
        events: Option<CancelEvents>,
    ) -> Result<CancelResult> {
        self.shared.gate.require_open()?;
        let now = instants::normalize(now);
        let targets = self.targets_for(events.is_some()).await?;
        let cancellation = Arc::new(Cancellation {
            settlement: Settlement { shared: Arc::clone(&self.shared), targets, now: self.shared.clock.now() },
            tenant_id,
            message_id,
            recipients: recipients.map(<[String]>::to_vec),
            at: now,
            events,
        });
        let (result, cancelled) = self
            .write_with_history(HistoryOf::Message(message_id), &cancellation, |session, cancellation| {
                Box::pin(cancellation.write(session))
            })
            .await?;
        for settled in cancelled {
            self.complete(settled, now).await?;
        }

        Ok(result)
    }

    pub async fn extend_leases(&self, delivery_ids: &[Uuid], owner: &str, until: OffsetDateTime) -> Result<u64> {
        self.shared
            .database
            .write(Part::Queue, (delivery_ids.to_vec(), owner.to_owned(), until), |session, (ids, owner, until)| {
                Box::pin(async move {
                    let mut sql = SqlBuilder::new("UPDATE delivery_queue SET lease_until = ");
                    sql.bind(*until).push(" WHERE lease_owner = ").bind(&*owner).push(" AND id IN ").in_list(ids);
                    session.execute(sql.sql(), sql.parameters()).await
                })
            })
            .await
    }

    pub async fn release_expired_leases(&self, now: OffsetDateTime) -> Result<u64> {
        let sql = "UPDATE delivery_queue SET lease_owner = NULL, lease_until = $2, possible_duplicate = true \
            WHERE lease_owner IS NOT NULL AND lease_until <= $1";
        self.change(sql, values![now, instants::EPOCH].into()).await
    }

    pub async fn release_owned_leases(&self, owner: &str) -> Result<u64> {
        let sql = "UPDATE delivery_queue SET lease_owner = NULL, lease_until = $2 WHERE lease_owner = $1";
        self.change(sql, values![owner.to_owned(), instants::EPOCH].into()).await
    }

    pub async fn sent_mail_outcomes(&self, max: usize) -> Result<Vec<SentMailOutcome>> {
        self.shared
            .database
            .read(Part::Queue, max, |session, max| {
                Box::pin(async move { stored::select(session, "ORDER BY id LIMIT $1", &values![*max]).await })
            })
            .await
    }

    pub async fn add_sent_mail_outcome(&self, outcome: &SentMailOutcome) -> Result<()> {
        self.shared.gate.require_open()?;
        self.shared
            .database
            .write(Part::Queue, outcome.clone(), |session, outcome| Box::pin(stored::insert(session, outcome)))
            .await
    }

    pub async fn forget_sent_mail_outcomes(&self, ids: &[Uuid]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }

        self.shared.gate.require_open()?;
        self.shared
            .database
            .write(Part::Queue, ids.to_vec(), |session, ids| {
                Box::pin(async move {
                    let mut sql = SqlBuilder::new("DELETE FROM sent_mail_outcome WHERE id IN ");
                    sql.in_list(ids);
                    session.execute(sql.sql(), sql.parameters()).await.map(drop)
                })
            })
            .await
    }

    pub async fn statistics(&self) -> Result<QueueStatistics> {
        self.shared
            .database
            .read(Part::Queue, self.shared.clock.now(), |session, now| Box::pin(read_statistics(session, *now)))
            .await
    }

    pub(crate) async fn clear_all_leases(&self) -> Result<()> {
        self.shared
            .database
            .write(Part::Queue, (), |session, ()| {
                Box::pin(async move {
                    let clear = |table: &str, also: &str| {
                        Statement::new(
                            format!(
                                "UPDATE {table} SET lease_owner = NULL, lease_until = $1{also} \
                                 WHERE lease_owner IS NOT NULL"
                            ),
                            values![instants::EPOCH],
                        )
                    };
                    let statements = [
                        clear("delivery_queue", ", possible_duplicate = true"),
                        clear("inbound_message", ""),
                        clear("webhook_outbox", ""),
                    ];
                    session.execute_all(&statements).await.map(drop)
                })
            })
            .await
    }

    pub(crate) async fn reconcile_spool(&self) -> Result<u64> {
        if !self.shared.options.records_history() {
            return self.change("DELETE FROM message_spool WHERE awaiting_retention", Vec::new()).await;
        }

        let waiting = self
            .shared
            .database
            .write(Part::Queue, RECONCILED_AT_ONCE, |session, max| {
                Box::pin(async move {
                    let sql = "SELECT message_id, tenant_id FROM message_spool WHERE awaiting_retention \
                        ORDER BY message_id LIMIT $1";
                    session.records(sql, &values![*max], |row| Ok((row.id()?, row.id()?))).await
                })
            })
            .await?;
        let mut retained = 0;
        for (message_id, tenant_id) in waiting {
            retained += u64::from(self.retain_raw(message_id, tenant_id, self.shared.clock.now()).await?);
        }

        Ok(retained)
    }

    async fn change(&self, sql: &'static str, parameters: Vec<Value<'static>>) -> Result<u64> {
        self.shared
            .database
            .write(Part::Queue, parameters, move |session, parameters| Box::pin(session.execute(sql, parameters)))
            .await
    }

    async fn targets_for(&self, has_events: bool) -> Result<Arc<[WebhookTarget]>> {
        if has_events { self.shared.webhook_targets().await } else { Ok(Arc::default()) }
    }

    async fn waiting_delivery(&self, delivery_id: Uuid) -> Result<Option<QueuedDelivery>> {
        self.shared
            .database
            .lookup(Part::Queue, delivery_id, |session, delivery_id| {
                Box::pin(find_delivery(session, *delivery_id, false))
            })
            .await
    }

    async fn write_with_history<I, T, F>(&self, history_of: HistoryOf, input: &Arc<I>, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s Arc<I>) -> Work<'s, T> + Copy + Send + Sync + 'static,
    {
        let mut attempt = 1;
        loop {
            let result = self.shared.database.write(Part::Queue, Arc::clone(input), work).await;
            let is_partition_missing =
                result.as_ref().is_err_and(|error| error.kind() == StorageErrorKind::MissingPartition);
            if !is_partition_missing || attempt == ATTEMPTS_WHEN_A_PARTITION_IS_MISSING {
                return result;
            }

            self.restore_partitions(history_of, attempt > 1).await?;
            attempt += 1;
        }
    }

    async fn restore_partitions(&self, history_of: HistoryOf, drops_idle_connections: bool) -> Result<()> {
        let message_id = match history_of {
            HistoryOf::Message(message_id) => Some(message_id),
            HistoryOf::Delivery(delivery_id) => {
                self.waiting_delivery(delivery_id).await?.map(|delivery| delivery.message_id)
            }
        };
        if let (Some(message_id), Some(pools)) = (message_id, self.shared.database.as_postgres()) {
            pools.restore_day(instants::day_of(message_id)).await?;
            if drops_idle_connections {
                pools.drop_idle_connections();
            }
        }

        Ok(())
    }

    async fn claim_where(
        &self,
        condition: &'static str,
        owner: &str,
        max: usize,
        now: OffsetDateTime,
        until: OffsetDateTime,
    ) -> Result<Vec<ClaimedDelivery>> {
        if max == 0 || self.shared.gate.is_closed() {
            return Ok(Vec::new());
        }

        self.shared
            .database
            .write(Part::Queue, (owner.to_owned(), max), move |session, (owner, max)| {
                Box::pin(async move {
                    let sql = format!(
                        "UPDATE delivery_queue SET lease_owner = $1, lease_until = $2, \
                         possible_duplicate = possible_duplicate OR lease_owner IS NOT NULL WHERE id IN (\
                         SELECT id FROM delivery_queue WHERE transfer_switch_id IS NULL AND {condition} LIMIT $4{}) \
                         RETURNING {CLAIM_COLUMNS}",
                        session.dialect().lock_free_rows()
                    );
                    let mut claimed = session.records(&sql, &values![owner, until, now, *max], read_claimed).await?;
                    claimed.sort_by_key(|(due_at, delivery)| (*due_at, delivery.delivery_id));
                    Ok(claimed.into_iter().map(|(_, delivery)| delivery).collect())
                })
            })
            .await
    }

    async fn record_accepted(&self, intake: &Arc<Intake>) {
        let written = self
            .shared
            .database
            .write(Part::History, Arc::clone(intake), |session, intake| {
                Box::pin(async move {
                    let statements = intake.history.as_ref().map(|history| history.statements(&intake.message));
                    session.execute_all(&statements.unwrap_or_default()).await.map(drop)
                })
            })
            .await;
        if let Err(error) = written {
            let message = format!(
                "History entry for accepted message {} could not be written; the message is queued regardless.",
                intake.message.message_id
            );
            self.shared.write_log(LogLevel::Error, &message, Some(&error));
        }
    }

    fn count_accepted(&self, message: &AcceptedMessage) {
        for same_domain in message.recipients.chunk_by(|a, b| a.address.domain() == b.address.domain()) {
            let key = StatKey {
                hour_start: instants::hour_start(message.received_at),
                tenant_id: message.tenant_id,
                sending_domain: message.sending_domain.clone().unwrap_or_default(),
                recipient_domain: same_domain[0].address.domain().to_owned(),
            };
            let count = i64::try_from(same_domain.len()).unwrap_or(i64::MAX);
            self.shared.counters.add(key, StatCounter::Accepted, count);
        }
    }

    async fn complete(&self, settled: Settled, at: OffsetDateTime) -> Result<()> {
        let settled = Arc::new(settled);
        if self.shared.dialect() == Dialect::Sqlite {
            self.record_settled(&settled, at).await?;
        }

        let Settled { delivery, plan, .. } = &*settled;
        for counter in &plan.counters {
            let key = StatKey {
                hour_start: instants::hour_start(at),
                tenant_id: delivery.tenant_id,
                sending_domain: delivery.sending_domain.clone().unwrap_or_default(),
                recipient_domain: delivery.recipient_domain.clone(),
            };
            self.shared.counters.add(key, *counter, 1);
        }

        for event in &plan.recent_events {
            self.shared.counters.add_recent(event.clone());
        }

        Ok(())
    }

    async fn record_settled(&self, settled: &Arc<Settled>, at: OffsetDateTime) -> Result<()> {
        let delivery = &settled.delivery;
        let is_raw_retained = settled.awaits_retention
            && self.retain_raw(delivery.message_id, delivery.tenant_id, instants::normalize(at)).await?;
        if !self.shared.options.records_history() || settled.plan.events.is_empty() {
            return Ok(());
        }

        let keeps_content = self.shared.options.content.retain;
        let written = self
            .shared
            .database
            .write(Part::History, Arc::clone(settled), move |session, settled| {
                Box::pin(async move {
                    let message_id = settled.delivery.message_id;
                    let history = AttemptHistory { plan: &settled.plan, message_id, is_raw_retained, keeps_content };
                    let statements = history.statements(session).await?;
                    session.execute_all(&statements).await.map(drop)
                })
            })
            .await;
        if let Err(error) = written {
            let message = format!("History events for delivery {} could not be written.", delivery.delivery_id);
            self.shared.write_log(LogLevel::Error, &message, Some(&error));
        }

        Ok(())
    }

    async fn retain_raw(&self, message_id: Uuid, tenant_id: Uuid, at: OffsetDateTime) -> Result<bool> {
        let Some(raw) = self.raw(message_id).await? else {
            return Ok(false);
        };
        let retained = RetainedRaw { message_id, tenant_id, raw, at };
        self.shared
            .database
            .write(Part::History, retained, |session, retained| Box::pin(history::retain(session, retained)))
            .await?;
        let sql = "DELETE FROM message_spool WHERE message_id = $1 AND awaiting_retention";
        self.change(sql, values![message_id].into()).await?;
        Ok(true)
    }
}

#[derive(Debug, Clone, Copy)]
enum HistoryOf {
    Message(Uuid),
    Delivery(Uuid),
}

struct Intake {
    message: AcceptedMessage,
    history: Option<AcceptedHistory>,
    now: OffsetDateTime,
    key_lifetime: Duration,
}

impl Intake {
    async fn write(&self, session: &mut Session) -> Result<IntakeResult> {
        let message = &self.message;
        if let Some(key) = &message.idempotency
            && let Some(duplicate) = self.reserve_key(session, key).await?
        {
            return Ok(duplicate);
        }

        let queued = (message.source == MessageSource::Mailbox).then(|| queued_outcome(message));
        let mut statements = Vec::with_capacity(message.recipients.len() + 2);
        let spool = values![
            message.message_id,
            message.tenant_id,
            &message.raw,
            message.raw.len(),
            message.recipients.len(),
            message.retain_raw,
            message.received_at,
        ];
        statements.push(Statement::new(INSERT_SPOOL, spool));
        for recipient in &message.recipients {
            let delivery = values![
                recipient.delivery_id,
                message.message_id,
                message.tenant_id,
                message.envelope_from.as_str(),
                recipient.address.as_str(),
                recipient.address.domain(),
                &message.sending_domain,
                message.source,
                message.received_at,
                message.expires_at,
                instants::EPOCH,
                message.headers_utf8,
            ];
            statements.push(Statement::new(INSERT_DELIVERY, delivery));
        }

        statements.extend(
            queued.as_ref().map(|queued| Statement::new(stored::insert_sql::<SentMailOutcome>(), queued.values())),
        );
        if let Some(history) = self.history.as_ref().filter(|_| session.dialect() == Dialect::Postgres) {
            statements.extend(history.statements(message));
        }

        session.finish(&statements).await.map_err(|error| self.name_duplicate(error))?;
        Ok(IntakeResult::Accepted(message.message_id))
    }

    async fn reserve_key(&self, session: &mut Session, key: &IdempotencyKey) -> Result<Option<IntakeResult>> {
        let expires_at = self.now + key.lifetime.unwrap_or(self.key_lifetime);
        for _ in 0..ATTEMPTS_TO_RESERVE_A_KEY {
            let reservation = values![
                self.message.tenant_id,
                &key.key,
                self.message.message_id,
                self.now,
                expires_at,
                &key.fingerprint,
            ];
            if session.execute(RESERVE_KEY, &reservation).await? > 0 {
                return Ok(None);
            }

            let sql = "SELECT message_id, fingerprint FROM api_idempotency_key \
                WHERE tenant_id = $1 AND idempotency_key = $2";
            let read = |row: &mut Row| {
                Ok(IntakeResult::DuplicateIdempotencyKey { message_id: row.id()?, fingerprint: row.opt_text()? })
            };
            let duplicate = session.record(sql, &values![self.message.tenant_id, &key.key], read).await?;
            if duplicate.is_some() {
                return Ok(duplicate);
            }
        }

        Err(StorageError::conflict(format!(
            "The idempotency key of message {} is being changed concurrently.",
            self.message.message_id
        )))
    }

    fn name_duplicate(&self, error: StorageError) -> StorageError {
        if !error.is_conflict() {
            return error;
        }

        let id = self.message.message_id;
        StorageError::conflict(format!("Message {id} or one of its deliveries already exists.")).caused_by(error)
    }
}

struct Settlement {
    shared: Arc<Shared>,
    targets: Arc<[WebhookTarget]>,
    now: OffsetDateTime,
}

struct Settled {
    delivery: QueuedDelivery,
    plan: AttemptPlan,
    awaits_retention: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpoolChange {
    Keep,
    Free,
    Retain,
}

impl Settlement {
    async fn settle(
        &self,
        session: &mut Session,
        delivery: QueuedDelivery,
        attempt: &DeliveryAttempt,
        is_last: bool,
    ) -> Result<Settled> {
        let plan = AttemptPlan::new(attempt, &delivery);
        let is_one_transaction = session.dialect() == Dialect::Postgres;
        let spool = self.count_down_spool(session, &delivery, &plan).await?;
        let is_raw_retained = spool == SpoolChange::Retain;
        let suppression = suppression_of(attempt, &delivery).filter(|_| is_one_transaction);
        let mut statements: Vec<Statement<'_>> = sent_mail_statement(&delivery, attempt).into_iter().collect();
        statements.push(queue_statement(delivery.delivery_id, &plan));
        if plan.counts_as_attempt() {
            let events = &attempt.webhook_events;
            statements.extend(webhooks::outbox_statements(events, &self.targets, delivery.tenant_id, attempt.at));
        }

        statements.extend(
            suppression
                .as_ref()
                .map(|suppression| Statement::new(stored::upsert_sql::<Suppression>(), suppression.values())),
        );
        statements.extend(spool_statements(session.dialect(), spool, delivery.message_id, attempt.at));
        let day = instants::day_of(delivery.message_id);
        if is_one_transaction && !plan.events.is_empty() && self.shared.keeps_metadata_of(day, self.now) {
            let history = AttemptHistory {
                plan: &plan,
                message_id: delivery.message_id,
                is_raw_retained,
                keeps_content: self.shared.options.content.retain,
            };
            statements.extend(history.statements(session).await?);
        }

        if is_last {
            session.finish(&statements).await?;
        } else {
            session.execute_all(&statements).await?;
        }

        drop(statements);
        Ok(Settled { delivery, plan, awaits_retention: is_raw_retained && !is_one_transaction })
    }

    async fn count_down_spool(
        &self,
        session: &mut Session,
        delivery: &QueuedDelivery,
        plan: &AttemptPlan,
    ) -> Result<SpoolChange> {
        if !plan.is_final() {
            return Ok(SpoolChange::Keep);
        }

        let read = |row: &mut Row| Ok((row.int()?, row.flag()?));
        let found = session.record(COUNT_DOWN_SPOOL, &values![delivery.message_id], read).await?;
        let day = instants::day_of(delivery.message_id);
        Ok(match found {
            Some((..=0, true)) if self.shared.keeps_content_of(day, self.now) => SpoolChange::Retain,
            Some((..=0, _)) => SpoolChange::Free,
            _ => SpoolChange::Keep,
        })
    }
}

fn queued_outcome(message: &AcceptedMessage) -> SentMailOutcome {
    SentMailOutcome {
        id: ids::new_id_at(message.received_at),
        message_id: message.message_id,
        tenant_id: message.tenant_id,
        sender: message.envelope_from.as_str().to_owned(),
        recipient: None,
        state: SentMailState::Queued,
        smtp_code: None,
        enhanced_code: None,
        message: None,
        mx_host: None,
        at: message.received_at,
    }
}

fn sent_mail_statement<'a>(delivery: &QueuedDelivery, attempt: &'a DeliveryAttempt) -> Option<Statement<'a>> {
    if delivery.source != MessageSource::Mailbox {
        return None;
    }

    let state = match attempt.outcome {
        DeliveryOutcome::Delivered => SentMailState::Delivered,
        DeliveryOutcome::Deferred { .. } if delivery.attempt == 0 => SentMailState::Deferred,
        DeliveryOutcome::Failed => SentMailState::Failed,
        DeliveryOutcome::Expired => SentMailState::Expired,
        DeliveryOutcome::Suppressed => SentMailState::Suppressed,
        DeliveryOutcome::Cancelled => SentMailState::Cancelled,
        DeliveryOutcome::Deferred { .. } | DeliveryOutcome::Held { .. } | DeliveryOutcome::AbortedBySwitch => {
            return None;
        }
    };
    let outcome = values![
        delivery.delivery_id,
        ids::new_id_at(attempt.at),
        state,
        attempt.smtp_code,
        &attempt.enhanced_code,
        &attempt.message,
        &attempt.mx_host,
        attempt.at,
    ];
    Some(Statement::new(INSERT_SENT_MAIL_OUTCOME, outcome))
}

fn queue_statement(delivery_id: Uuid, plan: &AttemptPlan) -> Statement<'_> {
    let no_lease = instants::EPOCH;
    match &plan.queue_change {
        QueueChange::Complete => Statement::new("DELETE FROM delivery_queue WHERE id = $1", values![delivery_id]),
        QueueChange::Hold { due_at, last_error } => Statement::new(
            "UPDATE delivery_queue SET due_at = $2, lease_owner = NULL, lease_until = $3, last_error = $4 WHERE id = $1",
            values![delivery_id, *due_at, no_lease, last_error],
        ),
        QueueChange::Reschedule { due_at, last_error } => Statement::new(
            "UPDATE delivery_queue SET attempt = attempt + 1, due_at = $2, lease_owner = NULL, lease_until = $3, \
             last_error = $4, possible_duplicate = possible_duplicate OR $5 WHERE id = $1",
            values![delivery_id, *due_at, no_lease, last_error, plan.marks_possible_duplicate],
        ),
        QueueChange::Requeue => Statement::new(
            "UPDATE delivery_queue SET lease_owner = NULL, lease_until = $2, \
             possible_duplicate = possible_duplicate OR $3 WHERE id = $1",
            values![delivery_id, no_lease, plan.marks_possible_duplicate],
        ),
    }
}

fn spool_statements(
    dialect: Dialect,
    change: SpoolChange,
    message_id: Uuid,
    at: OffsetDateTime,
) -> Vec<Statement<'static>> {
    let free = Statement::new("DELETE FROM message_spool WHERE message_id = $1", values![message_id]);
    match (change, dialect) {
        (SpoolChange::Keep, _) => Vec::new(),
        (SpoolChange::Free, _) => vec![free],
        (SpoolChange::Retain, Dialect::Postgres) => vec![history::retain_from_spool(message_id, at), free],
        (SpoolChange::Retain, Dialect::Sqlite) => vec![Statement::new(
            "UPDATE message_spool SET awaiting_retention = true WHERE message_id = $1",
            values![message_id],
        )],
    }
}

fn suppression_of(attempt: &DeliveryAttempt, delivery: &QueuedDelivery) -> Option<Suppression> {
    attempt.suppress.map(|reason| Suppression {
        tenant_id: delivery.tenant_id,
        address: text::normalize_name(&delivery.recipient),
        reason,
        source: Some(attempt_plan::describe_error(attempt).unwrap_or_else(|| "delivery".to_owned())),
        created_at: instants::normalize(attempt.at),
        message_id: Some(delivery.message_id),
    })
}

struct Cancellation {
    settlement: Settlement,
    tenant_id: Uuid,
    message_id: Uuid,
    recipients: Option<Vec<String>>,
    at: OffsetDateTime,
    events: Option<CancelEvents>,
}

impl Cancellation {
    async fn write(&self, session: &mut Session) -> Result<(CancelResult, Vec<Settled>)> {
        let sql = format!(
            "SELECT id, message_id, tenant_id, recipient, recipient_domain, sending_domain, source, attempt, \
             possible_duplicate, lease_owner, lease_until, transfer_switch_id, envelope_from FROM delivery_queue \
             WHERE message_id = $1 AND tenant_id = $2 ORDER BY id{}",
            session.dialect().lock_rows()
        );
        let read = |row: &mut Row| self.read_waiting(row);
        let mut waiting = session.records(&sql, &values![self.message_id, self.tenant_id], read).await?;
        self.settlement.shared.gate.require_open()?;
        let candidates = waiting.iter().map(|(_, candidate)| candidate.clone()).collect();
        let plan = CancelPlan::new(candidates, self.recipients.as_deref());
        let mut settled = Vec::with_capacity(plan.cancel.len());
        for cancelled in &plan.cancel {
            let position = waiting.iter().position(|(queued, _)| queued.delivery_id == cancelled.delivery_id);
            let Some((delivery, _)) = position.map(|position| waiting.swap_remove(position)) else {
                continue;
            };
            let attempt = cancelled.cancellation(self.message_id, self.tenant_id, self.at, self.events.as_ref());
            settled.push(self.settlement.settle(session, delivery, &attempt, false).await?);
        }

        Ok((plan.into_result(), settled))
    }

    fn read_waiting(&self, row: &mut Row) -> Result<(QueuedDelivery, WaitingDelivery)> {
        let mut delivery = read_delivery(row)?;
        let (lease_owner, lease_until) = (row.opt_text()?, row.time()?);
        let transfer_switch_id = row.opt_id()?;
        let hold = if transfer_switch_id.is_some() {
            CancelHold::TransferHeld
        } else if lease_until > self.at {
            CancelHold::Leased
        } else {
            CancelHold::None
        };
        delivery.possible_duplicate |= lease_owner.is_some();
        let waiting = WaitingDelivery {
            delivery_id: delivery.delivery_id,
            recipient: delivery.recipient.clone(),
            envelope_from: row.text()?,
            attempt: delivery.attempt,
            possible_duplicate: delivery.possible_duplicate,
            hold,
        };
        Ok((delivery, waiting))
    }
}

async fn find_delivery(session: &mut Session, delivery_id: Uuid, locks: bool) -> Result<Option<QueuedDelivery>> {
    let sql = format!(
        "SELECT id, message_id, tenant_id, recipient, recipient_domain, sending_domain, source, attempt, \
         possible_duplicate FROM delivery_queue WHERE id = $1{}",
        if locks { session.dialect().lock_rows() } else { "" }
    );
    session.record(&sql, &values![delivery_id], read_delivery).await
}

fn read_delivery(row: &mut Row) -> Result<QueuedDelivery> {
    Ok(QueuedDelivery {
        delivery_id: row.id()?,
        message_id: row.id()?,
        tenant_id: row.id()?,
        recipient: row.text()?,
        recipient_domain: row.text()?,
        sending_domain: row.opt_text()?,
        source: row.kind()?,
        attempt: row.int()?,
        possible_duplicate: row.flag()?,
    })
}

fn read_claimed(row: &mut Row) -> Result<(OffsetDateTime, ClaimedDelivery)> {
    let delivery = ClaimedDelivery {
        delivery_id: row.id()?,
        message_id: row.id()?,
        tenant_id: row.id()?,
        envelope_from: text::parse_address(&row.text()?)?,
        recipient: text::parse_address(&row.text()?)?,
        recipient_domain: row.text()?,
        attempt: row.int()?,
        created_at: row.time()?,
        expires_at: row.time()?,
        lease_until: row.time()?,
        last_error: row.opt_text()?,
        possible_duplicate: row.flag()?,
        sending_domain: row.opt_text()?,
        source: row.kind()?,
        headers_utf8: row.flag()?,
    };
    Ok((row.time()?, delivery))
}

async fn read_statistics(session: &mut Session, now: OffsetDateTime) -> Result<QueueStatistics> {
    let sql = "SELECT CAST(COALESCE(SUM(CASE WHEN lease_until <= $1 AND attempt = 0 THEN 1 ELSE 0 END), 0) AS bigint), \
        CAST(COALESCE(SUM(CASE WHEN lease_until > $1 THEN 1 ELSE 0 END), 0) AS bigint), \
        CAST(COALESCE(SUM(CASE WHEN lease_until <= $1 AND attempt > 0 THEN 1 ELSE 0 END), 0) AS bigint), \
        MIN(CASE WHEN lease_until <= $1 THEN due_at END) FROM delivery_queue";
    let read = |row: &mut Row| Ok((row.int()?, row.int()?, row.int()?, row.opt_time()?));
    let (queued, leased, deferred, oldest_due_at) = session.record(sql, &values![now], read).await?.unwrap_or_default();
    let spool = "SELECT CAST(COALESCE(SUM(size), 0) AS bigint) FROM message_spool";
    let spool_bytes = session.record(spool, &[], Row::int).await?.unwrap_or_default();
    Ok(QueueStatistics { queued, leased, deferred, oldest_due_at, spool_bytes })
}
