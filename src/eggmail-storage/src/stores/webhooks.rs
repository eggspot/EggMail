use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use eggmail_core::ids;
use time::OffsetDateTime;
use tokio::sync::Mutex;
use uuid::Uuid;

use super::shared::Shared;
use super::stored;
use crate::engine::{Dialect, Part, Row, Session, SqlBuilder, Statement, values};
use crate::error::Result;
use crate::instants;
use crate::records::{
    WebhookAttempt, WebhookAttemptResult, WebhookEndpoint, WebhookEventDraft, WebhookOutboxItem, WebhookOutboxState,
};
use crate::rules::webhook_subscriptions;

pub const PLATFORM_ENDPOINT_ID: Uuid = Uuid::nil();
const OTHER_REPLICAS_SEEN_WITHIN: Duration = Duration::from_secs(5);

const INSERT_ITEM: &str = "INSERT INTO webhook_outbox (id, endpoint_id, tenant_id, event_type, event_id, payload_json, \
    attempt, next_attempt_at, state, lease_owner, lease_until, created_at, finished_at) \
    VALUES ($1, $2, $3, $4, $5, $6, 0, $7, 0, NULL, $8, $7, NULL)";
const INSERT_ATTEMPT: &str = "INSERT INTO webhook_attempt (outbox_id, endpoint_id, tenant_id, at, status_code, \
    duration_ms, error_class, response_snippet) VALUES ($1, $2, $3, $4, $5, $6, $7, $8)";

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct WebhookTarget {
    pub(crate) endpoint_id: Uuid,
    pub(crate) tenant_id: Uuid,
    pub(crate) event_types: Vec<String>,
}

impl WebhookTarget {
    fn wants(&self, tenant_id: Uuid, event_type: &str) -> bool {
        self.tenant_id == tenant_id && webhook_subscriptions::matches(&self.event_types, event_type)
    }
}

#[derive(Clone)]
struct KnownTargets {
    version: u64,
    loaded_at: Duration,
    targets: Arc<[WebhookTarget]>,
}

#[derive(Default)]
pub(crate) struct WebhookTargets {
    known: RwLock<Option<KnownTargets>>,
    refreshing: Mutex<()>,
}

impl Shared {
    pub(crate) async fn webhook_targets(&self) -> Result<Arc<[WebhookTarget]>> {
        if let Some(targets) = self.fresh_targets() {
            return Ok(targets);
        }

        let known = self.known_targets().filter(|known| known.version == self.endpoint_version());
        let _refreshing = match (known, self.webhook_targets.refreshing.try_lock()) {
            (_, Ok(refreshing)) => refreshing,
            (Some(known), Err(_)) => return Ok(known.targets),
            (None, Err(_)) => self.webhook_targets.refreshing.lock().await,
        };
        if let Some(targets) = self.fresh_targets() {
            return Ok(targets);
        }

        let version = self.endpoint_version();
        let endpoints: Vec<WebhookEndpoint> = self
            .database
            .read(Part::Config, true, |session, is_enabled| {
                Box::pin(async move {
                    stored::select(session, "WHERE enabled = $1 ORDER BY created_at, id", &values![*is_enabled]).await
                })
            })
            .await?;
        let targets: Arc<[WebhookTarget]> = endpoints
            .into_iter()
            .map(|endpoint| WebhookTarget {
                endpoint_id: endpoint.id,
                tenant_id: endpoint.tenant_id,
                event_types: endpoint.event_types,
            })
            .collect();
        let known = KnownTargets { version, loaded_at: self.clock.monotonic(), targets: Arc::clone(&targets) };
        *self.webhook_targets.known.write().unwrap_or_else(PoisonError::into_inner) = Some(known);
        Ok(targets)
    }

    fn fresh_targets(&self) -> Option<Arc<[WebhookTarget]>> {
        let known = self.known_targets().filter(|known| known.version == self.endpoint_version())?;
        let is_current = self.dialect() == Dialect::Sqlite
            || self.clock.elapsed_since(known.loaded_at) < OTHER_REPLICAS_SEEN_WITHIN;
        is_current.then_some(known.targets)
    }

    fn known_targets(&self) -> Option<KnownTargets> {
        self.webhook_targets.known.read().unwrap_or_else(PoisonError::into_inner).clone()
    }

    fn endpoint_version(&self) -> u64 {
        self.webhook_endpoint_version.load(Ordering::Acquire)
    }
}

pub(super) fn outbox_statements<'a>(
    events: &'a [WebhookEventDraft],
    targets: &[WebhookTarget],
    tenant_id: Uuid,
    at: OffsetDateTime,
) -> Vec<Statement<'a>> {
    let mut statements = Vec::new();
    for event in events {
        for target in targets.iter().filter(|target| target.wants(tenant_id, &event.event_type)) {
            statements.push(insert_item(ids::new_id_at(at), target.endpoint_id, tenant_id, event, at));
        }
    }

    statements
}

fn insert_item(
    id: Uuid,
    endpoint_id: Uuid,
    tenant_id: Uuid,
    event: &WebhookEventDraft,
    at: OffsetDateTime,
) -> Statement<'_> {
    let parameters = values![
        id,
        endpoint_id,
        tenant_id,
        &event.event_type,
        event.event_id,
        &event.payload_json,
        at,
        instants::EPOCH,
    ];
    Statement::new(INSERT_ITEM, parameters)
}

#[derive(Clone)]
pub struct WebhookOutbox {
    shared: Arc<Shared>,
}

impl WebhookOutbox {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    pub fn may_have_subscribers(&self, tenant_id: Uuid, event_type: &str) -> bool {
        self.shared
            .fresh_targets()
            .is_none_or(|targets| targets.iter().any(|target| target.wants(tenant_id, event_type)))
    }

    pub async fn enqueue(&self, tenant_id: Uuid, event: &WebhookEventDraft, now: OffsetDateTime) -> Result<usize> {
        let targets = self.shared.webhook_targets().await?;
        if !targets.iter().any(|target| target.wants(tenant_id, &event.event_type)) {
            return Ok(0);
        }

        self.shared
            .database
            .write(Part::Queue, (tenant_id, event.clone(), now, targets), |session, input| {
                Box::pin(async move {
                    let (tenant_id, event, now, targets) = input;
                    let statements = outbox_statements(std::slice::from_ref(event), targets, *tenant_id, *now);
                    session.finish(&statements).await?;
                    Ok(statements.len())
                })
            })
            .await
    }

    pub async fn enqueue_for_endpoint(
        &self,
        tenant_id: Uuid,
        endpoint_id: Uuid,
        event: &WebhookEventDraft,
        now: OffsetDateTime,
    ) -> Result<Option<Uuid>> {
        let targets = self.shared.webhook_targets().await?;
        if !targets.iter().any(|target| target.tenant_id == tenant_id && target.endpoint_id == endpoint_id) {
            return Ok(None);
        }

        self.add_item(tenant_id, endpoint_id, event, now).await.map(Some)
    }

    pub async fn enqueue_for_platform(
        &self,
        tenant_id: Uuid,
        event: &WebhookEventDraft,
        now: OffsetDateTime,
    ) -> Result<Uuid> {
        self.add_item(tenant_id, PLATFORM_ENDPOINT_ID, event, now).await
    }

    async fn add_item(
        &self,
        tenant_id: Uuid,
        endpoint_id: Uuid,
        event: &WebhookEventDraft,
        now: OffsetDateTime,
    ) -> Result<Uuid> {
        let id = ids::new_id_at(now);
        self.shared
            .database
            .write(Part::Queue, event.clone(), move |session, event| {
                Box::pin(async move {
                    session.finish(&[insert_item(id, endpoint_id, tenant_id, event, now)]).await.map(drop)
                })
            })
            .await?;
        Ok(id)
    }

    pub async fn claim(
        &self,
        owner: &str,
        max: usize,
        now: OffsetDateTime,
        lease: Duration,
    ) -> Result<Vec<WebhookOutboxItem>> {
        self.claim_except_for(&[], owner, max, now, lease).await
    }

    pub async fn claim_except_for(
        &self,
        busy_endpoints: &[Uuid],
        owner: &str,
        max: usize,
        now: OffsetDateTime,
        lease: Duration,
    ) -> Result<Vec<WebhookOutboxItem>> {
        if max == 0 || self.shared.gate.is_closed() {
            return Ok(Vec::new());
        }

        let claim = OutboxClaim {
            owner: owner.to_owned(),
            max,
            now,
            until: now + lease,
            busy_endpoints: busy_endpoints.to_vec(),
        };
        self.shared
            .database
            .write(Part::Queue, claim, |session, claim| {
                Box::pin(async move {
                    let query = claim.query(session.dialect());
                    let mut items = session.records(query.sql(), query.parameters(), read_item).await?;
                    items.sort_by_key(|item| (item.next_attempt_at, item.id));
                    Ok(items)
                })
            })
            .await
    }

    pub async fn give_back(&self, owner: &str, item_ids: &[Uuid]) -> Result<()> {
        if item_ids.is_empty() {
            return Ok(());
        }

        self.shared
            .database
            .write(Part::Queue, (owner.to_owned(), item_ids.to_vec()), |session, (owner, item_ids)| {
                Box::pin(async move {
                    let mut query = SqlBuilder::new("UPDATE webhook_outbox SET lease_owner = NULL, lease_until = ");
                    query.bind(instants::EPOCH).push(" WHERE state = 0").and("lease_owner = ", owner.as_str());
                    query.push(" AND id IN ").in_list(item_ids);
                    session.execute(query.sql(), query.parameters()).await.map(drop)
                })
            })
            .await
    }

    pub async fn complete(
        &self,
        item_id: Uuid,
        attempt: &WebhookAttempt,
        result: WebhookAttemptResult,
    ) -> Result<()> {
        let completion = Arc::new(Completion { item_id, attempt: attempt.clone(), result });
        let item = self
            .shared
            .database
            .write(Part::Queue, Arc::clone(&completion), |session, completion| {
                Box::pin(async move {
                    let item = completion.finish_item(session).await?;
                    if let Some(item) = item
                        && session.dialect() == Dialect::Postgres
                    {
                        completion.record_attempt(session, item).await?;
                    }

                    Ok(item)
                })
            })
            .await?;
        match item {
            Some(item) if self.shared.dialect() == Dialect::Sqlite => {
                self.shared
                    .database
                    .write(Part::Stats, (completion, item), |session, (completion, item)| {
                        Box::pin(completion.record_attempt(session, *item))
                    })
                    .await
            }
            _ => Ok(()),
        }
    }

    pub async fn attempts(&self, tenant_id: Uuid, endpoint_id: Uuid, max: usize) -> Result<Vec<WebhookAttempt>> {
        let part_of_attempts = match self.shared.dialect() {
            Dialect::Sqlite => Part::Stats,
            Dialect::Postgres => Part::Queue,
        };
        let mut attempts = self
            .shared
            .database
            .read(part_of_attempts, (tenant_id, endpoint_id, max), |session, (tenant_id, endpoint_id, max)| {
                Box::pin(async move {
                    let sql = "SELECT outbox_id, at, status_code, duration_ms, error_class, response_snippet \
                        FROM webhook_attempt WHERE tenant_id = $1 AND endpoint_id = $2 ORDER BY seq DESC LIMIT $3";
                    session.records(sql, &values![*tenant_id, *endpoint_id, *max], read_attempt).await
                })
            })
            .await?;
        if attempts.is_empty() {
            return Ok(attempts);
        }

        let item_ids: Vec<Uuid> = attempts.iter().map(|attempt| attempt.outbox_id).collect();
        let types: HashMap<Uuid, String> = self
            .shared
            .database
            .read(Part::Queue, (tenant_id, item_ids), |session, (tenant_id, item_ids)| {
                Box::pin(async move {
                    let mut query = SqlBuilder::new("SELECT id, event_type FROM webhook_outbox WHERE tenant_id = ");
                    query.bind(*tenant_id).push(" AND id IN ").in_list(item_ids);
                    let read = |row: &mut Row| Ok((row.id()?, row.text()?));
                    Ok(session.records(query.sql(), query.parameters(), read).await?.into_iter().collect())
                })
            })
            .await?;
        for attempt in &mut attempts {
            attempt.event_type = types.get(&attempt.outbox_id).cloned();
        }

        Ok(attempts)
    }

    pub async fn replay(&self, tenant_id: Uuid, item_id: Uuid, now: OffsetDateTime) -> Result<bool> {
        let parameters = [tenant_id, item_id];
        let changed = self
            .shared
            .database
            .write(Part::Queue, parameters, move |session, [tenant_id, item_id]| {
                Box::pin(async move {
                    let sql = "UPDATE webhook_outbox SET state = 0, attempt = 0, next_attempt_at = $3, \
                        lease_owner = NULL, lease_until = $4, finished_at = NULL \
                        WHERE id = $1 AND tenant_id = $2 AND state <> 0 AND endpoint_id <> $5";
                    let parameters = values![*item_id, *tenant_id, now, instants::EPOCH, PLATFORM_ENDPOINT_ID];
                    session.execute(sql, &parameters).await
                })
            })
            .await?;
        Ok(changed > 0)
    }
}

struct OutboxClaim {
    owner: String,
    max: usize,
    now: OffsetDateTime,
    until: OffsetDateTime,
    busy_endpoints: Vec<Uuid>,
}

impl OutboxClaim {
    fn query(&self, dialect: Dialect) -> SqlBuilder<'_> {
        let mut query = SqlBuilder::new("UPDATE webhook_outbox SET lease_owner = ");
        query.bind(self.owner.as_str()).push(", lease_until = ").bind(self.until).push(
            " WHERE id IN (SELECT id FROM webhook_outbox WHERE transfer_switch_id IS NULL AND state = 0",
        );
        query.and("next_attempt_at <= ", self.now).and("lease_until <= ", self.now);
        if !self.busy_endpoints.is_empty() {
            query.push(" AND endpoint_id NOT IN ").in_list(&self.busy_endpoints);
        }

        query.push(" ORDER BY next_attempt_at, id LIMIT ").bind(self.max).push(dialect.lock_free_rows()).push(
            ") RETURNING id, endpoint_id, tenant_id, event_type, event_id, payload_json, attempt, \
             next_attempt_at, created_at",
        );
        query
    }
}

struct Completion {
    item_id: Uuid,
    attempt: WebhookAttempt,
    result: WebhookAttemptResult,
}

#[derive(Clone, Copy)]
struct FinishedItem {
    endpoint_id: Uuid,
    tenant_id: Uuid,
}

impl Completion {
    async fn finish_item(&self, session: &mut Session) -> Result<Option<FinishedItem>> {
        let (state, next_attempt_at) = match self.result {
            WebhookAttemptResult::Delivered => (WebhookOutboxState::Delivered, None),
            WebhookAttemptResult::Failed => (WebhookOutboxState::Failed, None),
            WebhookAttemptResult::RetryAt(at) => (WebhookOutboxState::Pending, Some(at)),
        };
        let finished_at = next_attempt_at.is_none().then_some(self.attempt.at);
        let sql = "UPDATE webhook_outbox SET attempt = attempt + 1, state = $2, \
            next_attempt_at = COALESCE($3, next_attempt_at), lease_owner = NULL, lease_until = $4, finished_at = $5 \
            WHERE id = $1 RETURNING endpoint_id, tenant_id";
        let parameters = values![self.item_id, state, next_attempt_at, instants::EPOCH, finished_at];
        session
            .record(sql, &parameters, |row| Ok(FinishedItem { endpoint_id: row.id()?, tenant_id: row.id()? }))
            .await
    }

    async fn record_attempt(&self, session: &mut Session, item: FinishedItem) -> Result<()> {
        let attempt = &self.attempt;
        let duration_ms = u64::try_from(attempt.duration.as_millis()).unwrap_or(u64::MAX);
        let parameters = values![
            self.item_id,
            item.endpoint_id,
            item.tenant_id,
            attempt.at,
            attempt.status_code,
            duration_ms,
            &attempt.error_class,
            &attempt.response_snippet,
        ];
        session.finish(&[Statement::new(INSERT_ATTEMPT, parameters)]).await.map(drop)
    }
}

fn read_item(row: &mut Row) -> Result<WebhookOutboxItem> {
    Ok(WebhookOutboxItem {
        id: row.id()?,
        endpoint_id: row.id()?,
        tenant_id: row.id()?,
        event_type: row.text()?,
        event_id: row.id()?,
        payload_json: row.text()?,
        attempt: row.int()?,
        next_attempt_at: row.time()?,
        created_at: row.time()?,
    })
}

fn read_attempt(row: &mut Row) -> Result<WebhookAttempt> {
    Ok(WebhookAttempt {
        outbox_id: row.id()?,
        at: row.time()?,
        status_code: row.opt_small()?,
        duration: Duration::from_millis(row.small()?),
        error_class: row.opt_text()?,
        response_snippet: row.opt_text()?,
        event_type: None,
    })
}
