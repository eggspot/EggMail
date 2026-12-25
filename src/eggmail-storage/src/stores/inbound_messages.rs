use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use time::OffsetDateTime;
use uuid::Uuid;

use super::object_bodies;
use super::shared::Shared;
use crate::engine::{Dialect, Part, Row, Session, SqlBuilder, Statement, Value, Work, values};
use crate::error::{Result, StorageError};
use crate::records::{
    BodyKind, ClaimedInboundAction, DomainBytes, ForwardBacklog, HeldGatewayMail, InboundActionKind,
    InboundActionOutcome, InboundActionProgress, InboundActionState, InboundAuthResults, InboundClaimLimits,
    InboundDmarcDisposition, InboundMessage, InboundMessageDraft, InboundMessageQuery, InboundRetryResult,
    InboundUsage, Page, StoredBody,
};
use crate::rules::{inbound_routing, inbound_text};
use crate::{cursors, instants, text};

const MAX_BATCH_ROWS: usize = 100;
const MAX_BATCH_BYTES: i64 = 64 * 1024 * 1024;
const MAX_EXCEPTIONS: usize = 1000;
const ERASURE_PAUSE: Duration = Duration::from_millis(25);

const COLUMNS: &str = "id, tenant_id, domain_id, domain, received_at, remote_address, helo, tls_used, envelope_from, \
    envelope_to, subject, size, spf, spf_domain, spf_helo, dkim, dkim_domain, dmarc, dmarc_policy, arc, disposition, \
    route_id, action_kind, action_state, action_attempts, action_next_attempt_at, action_finished_at, \
    action_last_error, action_note, forward_message_id, has_raw, retry_generation";
const INSERT_REST: &str = "$1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20, \
    $21, $22, $23, $24, 0, $25, $26, NULL, $27, NULL, $28, 0, NULL, 0, $29, NULL";
const INSERT_RAW: &str =
    "INSERT INTO inbound_message_raw (message_id, tenant_id, raw, object_key) VALUES ($1, $2, $3, NULL)";
const PENDING: &str = "action_state = 0 AND action_kind <> 4";
const PENDING_FOR_GATEWAY: &str = "action_state = 0 AND action_kind = 4";

#[derive(Clone)]
pub struct InboundMessageStore {
    shared: Arc<Shared>,
}

impl InboundMessageStore {
    pub(crate) fn new(shared: Arc<Shared>) -> Self {
        Self { shared }
    }

    pub async fn accept(&self, mut drafts: Vec<InboundMessageDraft>) -> Result<()> {
        if drafts.is_empty() {
            return Err(StorageError::invalid_input("A transaction needs at least one message."));
        }

        if drafts.iter().any(|draft| draft.id.get_version_num() != 7) {
            return Err(StorageError::invalid_input("An inbound message id must be a version 7 UUID."));
        }

        self.shared.gate.require_open()?;
        drafts.iter_mut().for_each(clean);
        self.write(drafts, |session, drafts| {
            Box::pin(async move {
                let insert = format!(
                    "INSERT INTO inbound_message ({COLUMNS}, lease_owner, claim_sequence, lease_until, \
                        transfer_switch_id) VALUES ({INSERT_REST})"
                );
                let mut statements = Vec::with_capacity(drafts.len() * 2);
                for draft in drafts {
                    statements.push(Statement::new(insert.as_str(), values_of(draft)));
                    if draft.action_kind.stores_body() {
                        statements.push(Statement::new(INSERT_RAW, values![draft.id, draft.tenant_id, &draft.raw]));
                    }
                }

                session.finish(&statements).await.map(drop).map_err(name_duplicate)
            })
        })
        .await
    }

    pub async fn search(&self, query: &InboundMessageQuery) -> Result<Page<InboundMessage>> {
        let limit = query.limit.clamp(1, inbound_routing::MAX_PAGE_SIZE);
        let before = match query.cursor.as_deref().map(|cursor| cursors::decode(cursor)?.parse::<Uuid>().ok()) {
            None => None,
            Some(Some(id)) => Some(id),
            Some(None) => return Ok(Page::empty()),
        };
        let rows = self
            .read((query.clone(), before, limit), |session, (query, before, limit)| {
                Box::pin(async move {
                    let mut sql = SqlBuilder::new(format!("SELECT {COLUMNS} FROM inbound_message WHERE "));
                    add_filter(&mut sql, query, session.dialect());
                    sql.and_if("id < ", *before).push(" ORDER BY id DESC LIMIT ").bind(*limit + 1);
                    session.records(sql.sql(), sql.parameters(), read_message).await
                })
            })
            .await?;
        Ok(Page::of_rows(rows, limit, |message| cursors::encode(&message.id.to_string())))
    }

    pub async fn message(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<InboundMessage>> {
        self.read((tenant_id, id), |session, (tenant_id, id)| {
            Box::pin(async move {
                let sql = format!("SELECT {COLUMNS} FROM inbound_message WHERE id = $1 AND tenant_id = $2");
                session.record(&sql, &values![*id, *tenant_id], read_message).await
            })
        })
        .await
    }

    pub async fn raw(&self, tenant_id: Uuid, id: Uuid) -> Result<Option<StoredBody>> {
        self.read((tenant_id, id), |session, (tenant_id, id)| {
            Box::pin(async move {
                let sql = "SELECT raw, object_key FROM inbound_message_raw WHERE message_id = $1 AND tenant_id = $2";
                session.record(sql, &values![*id, *tenant_id], read_body).await
            })
        })
        .await
    }

    pub async fn delete(&self, tenant_id: Uuid, id: Uuid) -> Result<bool> {
        self.shared.gate.require_open()?;
        let delete_after = self.shared.delete_objects_after(self.shared.clock.now());
        self.write((tenant_id, id, delete_after), |session, (tenant_id, id, delete_after)| {
            Box::pin(async move {
                let sql = "DELETE FROM inbound_message WHERE id = $1 AND tenant_id = $2";
                let is_deleted = session.execute(sql, &values![*id, *tenant_id]).await? > 0;
                if is_deleted {
                    delete_bodies(session, &[*id], *delete_after).await?;
                }

                Ok(is_deleted)
            })
        })
        .await
    }

    pub async fn delete_matching(&self, query: &InboundMessageQuery) -> Result<u64> {
        if !inbound_routing::has_filter(query) {
            return Err(StorageError::invalid_input("An erasure needs at least one filter besides the tenant."));
        }

        self.shared.gate.require_open()?;
        self.delete_in_batches(Scope::Matching(query.clone()), MAX_BATCH_ROWS, ERASURE_PAUSE).await
    }

    pub async fn retry(&self, tenant_id: Uuid, id: Uuid, now: OffsetDateTime) -> Result<InboundRetryResult> {
        self.shared.gate.require_open()?;
        self.write((tenant_id, id, now), |session, (tenant_id, id, now)| {
            Box::pin(retry_action(session, *tenant_id, *id, *now))
        })
        .await
    }

    pub async fn forward_backlog(&self, tenant_id: Uuid, sending_domain: &str) -> Result<ForwardBacklog> {
        self.read((tenant_id, text::normalize_domain(sending_domain)), |session, (tenant_id, domain)| {
            Box::pin(async move {
                let sql = "SELECT COUNT(DISTINCT message_id), \
                    COUNT(DISTINCT CASE WHEN sending_domain = $2 THEN message_id END), \
                    (SELECT CAST(COALESCE(SUM(size), 0) AS bigint) FROM message_spool WHERE message_id IN \
                    (SELECT message_id FROM delivery_queue WHERE tenant_id = $1 AND source = 4)) \
                    FROM delivery_queue WHERE tenant_id = $1 AND source = 4";
                let read = |row: &mut Row| {
                    Ok(ForwardBacklog {
                        tenant_messages: row.int()?,
                        domain_messages: row.int()?,
                        tenant_bytes: row.int()?,
                    })
                };
                Ok(session.record(sql, &values![*tenant_id, domain], read).await?.unwrap_or_default())
            })
        })
        .await
    }

    pub async fn count_actions(&self, state: InboundActionState) -> Result<i64> {
        self.read(state, |session, state| {
            Box::pin(async move {
                let sql = "SELECT COUNT(*) FROM inbound_message WHERE action_state = $1";
                Ok(session.record(sql, &values![*state], Row::int).await?.unwrap_or(0))
            })
        })
        .await
    }

    pub async fn claim_actions(
        &self,
        owner: &str,
        max: usize,
        now: OffsetDateTime,
        lease: Duration,
        limits: &InboundClaimLimits,
    ) -> Result<Vec<ClaimedInboundAction>> {
        let scope = if limits.is_unrestricted() { ClaimScope::AnyTenant } else { ClaimScope::Fairly(limits.clone()) };
        self.claim(Claim { owner: owner.to_owned(), max, now, until: now + lease, scope }).await
    }

    pub async fn claim_gateway_actions(
        &self,
        link_id: Uuid,
        owner: &str,
        max: usize,
        now: OffsetDateTime,
        lease: Duration,
    ) -> Result<Vec<ClaimedInboundAction>> {
        let scope = ClaimScope::Gateway { link_id, received_before: None };
        self.claim(Claim { owner: owner.to_owned(), max, now, until: now + lease, scope }).await
    }

    pub async fn claim_overdue_gateway_actions(
        &self,
        link_id: Uuid,
        received_before: OffsetDateTime,
        owner: &str,
        max: usize,
        now: OffsetDateTime,
        lease: Duration,
    ) -> Result<Vec<ClaimedInboundAction>> {
        let scope = ClaimScope::Gateway { link_id, received_before: Some(received_before) };
        self.claim(Claim { owner: owner.to_owned(), max, now, until: now + lease, scope }).await
    }

    pub async fn held_gateway_mail(&self, link_id: Option<Uuid>) -> Result<Vec<HeldGatewayMail>> {
        self.read(link_id, |session, link_id| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(format!(
                    "SELECT route_id, COUNT(*), CAST(SUM(size) AS bigint), MIN(received_at) FROM inbound_message \
                     WHERE {PENDING_FOR_GATEWAY} AND route_id IS NOT NULL"
                ));
                sql.and_if("route_id = ", *link_id).push(" GROUP BY route_id ORDER BY route_id");
                let read = |row: &mut Row| {
                    Ok(HeldGatewayMail {
                        link_id: row.id()?,
                        messages: row.int()?,
                        bytes: row.int()?,
                        oldest_received_at: row.time()?,
                    })
                };
                session.records(sql.sql(), sql.parameters(), read).await
            })
        })
        .await
    }

    pub async fn extend_lease(&self, id: Uuid, owner: &str, until: OffsetDateTime) -> Result<bool> {
        self.write((id, owner.to_owned(), until), |session, (id, owner, until)| {
            Box::pin(async move {
                let sql = "UPDATE inbound_message SET lease_until = $3 WHERE id = $1 AND lease_owner = $2";
                Ok(session.execute(sql, &values![*id, owner, *until]).await? > 0)
            })
        })
        .await
    }

    pub async fn complete_action(&self, id: Uuid, owner: &str, outcome: InboundActionOutcome) -> Result<bool> {
        let delete_after = self.shared.delete_objects_after(self.shared.clock.now());
        self.write((id, owner.to_owned(), outcome, delete_after), |session, (id, owner, outcome, delete_after)| {
            Box::pin(async move {
                if !finish_action(session, *id, owner, outcome).await? {
                    return Ok(false);
                }

                if outcome.free_body {
                    delete_bodies(session, &[*id], *delete_after).await?;
                }

                Ok(true)
            })
        })
        .await
    }

    pub async fn release_owned_leases(&self, owner: &str) -> Result<u64> {
        self.write(owner.to_owned(), |session, owner| {
            Box::pin(async move {
                let sql = "UPDATE inbound_message SET lease_owner = NULL, lease_until = $2, \
                    action_attempts = CASE WHEN action_attempts > 0 THEN action_attempts - 1 ELSE 0 END \
                    WHERE lease_owner = $1 AND action_state = 0";
                session.execute(sql, &values![owner, instants::EPOCH]).await
            })
        })
        .await
    }

    pub async fn usage(&self, tenant_id: Option<Uuid>, domain_id: Option<Uuid>) -> Result<InboundUsage> {
        self.read((tenant_id, domain_id), |session, (tenant_id, domain_id)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(
                    "SELECT COUNT(*), CAST(COALESCE(SUM(CASE WHEN has_raw THEN size ELSE 0 END), 0) AS bigint), \
                     COUNT(CASE WHEN action_state = 0 THEN 1 END), COUNT(CASE WHEN action_state = 2 THEN 1 END), \
                     MIN(CASE WHEN action_state = 0 THEN received_at END) FROM inbound_message WHERE true",
                );
                sql.and_if("tenant_id = ", *tenant_id).and_if("domain_id = ", *domain_id);
                let read = |row: &mut Row| {
                    Ok(InboundUsage {
                        messages: row.int()?,
                        body_bytes: row.int()?,
                        pending: row.int()?,
                        failed: row.int()?,
                        oldest_pending_at: row.opt_time()?,
                    })
                };
                Ok(session.record(sql.sql(), sql.parameters(), read).await?.unwrap_or_default())
            })
        })
        .await
    }

    pub async fn stored_bytes(&self, tenant_ids: Option<&[Uuid]>) -> Result<Vec<DomainBytes>> {
        self.read(tenant_ids.map(<[Uuid]>::to_vec), |session, tenant_ids| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(
                    "SELECT tenant_id, domain_id, CAST(SUM(size) AS bigint) FROM inbound_message WHERE has_raw = true",
                );
                if let Some(tenant_ids) = tenant_ids {
                    sql.push(" AND tenant_id IN ").in_list(tenant_ids);
                }

                sql.push(" GROUP BY tenant_id, domain_id ORDER BY tenant_id, domain_id");
                let read = |row: &mut Row| {
                    Ok(DomainBytes { tenant_id: row.id()?, domain_id: Some(row.id()?), bytes: row.int()? })
                };
                session.records(sql.sql(), sql.parameters(), read).await
            })
        })
        .await
    }

    pub(crate) async fn remove_expired(
        &self,
        days_by_domain: &HashMap<Uuid, Option<i64>>,
        now: OffsetDateTime,
        batch: usize,
        pause: Duration,
    ) -> Result<u64> {
        let settings = &self.shared.options.inbound;
        let (server_days, ceiling_days) = (i64::from(settings.retention_days), i64::from(settings.max_retention_days));
        let rows = batch.clamp(1, MAX_BATCH_ROWS);
        let cutoff_of = |days: Option<i64>| {
            inbound_routing::retention_cutoff(now, inbound_routing::retention_days(days, server_days, ceiling_days))
        };
        let own_days = || days_by_domain.iter().filter_map(|(domain_id, days)| days.map(|days| (*domain_id, days)));
        let mut removed = 0;
        for (domain_id, days) in own_days() {
            if let Some(before) = cutoff_of(Some(days)) {
                removed += self.delete_in_batches(Scope::OfDomain { domain_id, before }, rows, pause).await?;
            }
        }

        if let Some(before) = cutoff_of(None) {
            let except = own_days().map(|(domain_id, _)| domain_id).collect();
            for scope in scopes_of_other_domains(except, before) {
                removed += self.delete_in_batches(scope, rows, pause).await?;
            }
        }

        Ok(removed)
    }

    async fn claim(&self, claim: Claim) -> Result<Vec<ClaimedInboundAction>> {
        if claim.owner.is_empty() {
            return Err(StorageError::invalid_input("A claim needs an owner."));
        }

        if claim.max == 0 || self.shared.gate.is_closed() {
            return Ok(Vec::new());
        }

        self.write(claim, |session, claim| Box::pin(claim.run(session))).await
    }

    async fn delete_in_batches(&self, scope: Scope, rows: usize, pause: Duration) -> Result<u64> {
        let scope = Arc::new(scope);
        let mut last = None;
        let mut total = 0;
        loop {
            let found = self
                .read((Arc::clone(&scope), last, rows), |session, (scope, last, rows)| {
                    Box::pin(scope.next(session, *last, *rows))
                })
                .await?;
            let batch = within_byte_budget(&found);
            let Some(last_row) = batch.last() else {
                return Ok(total);
            };
            last = Some((last_row.received_at, last_row.id));
            let is_finished = found.len() < rows && batch.len() == found.len();
            let ids: Vec<Uuid> = batch.iter().map(|row| row.id).collect();
            let delete_after = self.shared.delete_objects_after(self.shared.clock.now());
            let settled_only = scope.is_settled_only();
            total += self
                .write((ids, settled_only, delete_after), |session, (ids, settled_only, delete_after)| {
                    Box::pin(delete_messages(session, ids, *settled_only, *delete_after))
                })
                .await?;
            if is_finished {
                return Ok(total);
            }

            tokio::time::sleep(pause).await;
        }
    }

    async fn read<I, T, F>(&self, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        self.shared.database.read(Part::Queue, input, work).await
    }

    async fn write<I, T, F>(&self, input: I, work: F) -> Result<T>
    where
        I: Send + Sync + 'static,
        T: Send + 'static,
        F: for<'s> Fn(&'s mut Session, &'s I) -> Work<'s, T> + Send + Sync + 'static,
    {
        self.shared.database.write(Part::Queue, input, work).await
    }
}

fn clean(draft: &mut InboundMessageDraft) {
    let short = |text: &str| inbound_text::clean_text(text, inbound_text::MAX_TEXT_LENGTH);
    let short_or_none = |text: &mut Option<String>| *text = text.as_deref().and_then(short);
    let address = |text: &str| {
        inbound_text::clean_text(text, inbound_text::MAX_ADDRESS_LENGTH).unwrap_or_default().to_lowercase()
    };
    draft.domain = short(&draft.domain).unwrap_or_default().to_lowercase();
    draft.remote_address = short(&draft.remote_address).unwrap_or_default();
    draft.envelope_from = address(&draft.envelope_from);
    draft.envelope_to = address(&draft.envelope_to);
    draft.subject = draft.subject.as_deref().and_then(inbound_text::clean_subject);
    short_or_none(&mut draft.helo);
    short_or_none(&mut draft.auth.spf_domain);
    short_or_none(&mut draft.auth.dkim_domain);
    short_or_none(&mut draft.auth.dmarc_policy);
}

fn values_of(draft: &InboundMessageDraft) -> Vec<Value<'_>> {
    let state = draft.action_kind.initial_state();
    let received_at = draft.received_at;
    let auth = &draft.auth;
    values![
        draft.id,
        draft.tenant_id,
        draft.domain_id,
        &draft.domain,
        received_at,
        &draft.remote_address,
        &draft.helo,
        draft.tls_used,
        &draft.envelope_from,
        &draft.envelope_to,
        &draft.subject,
        draft.raw.len(),
        auth.spf,
        &auth.spf_domain,
        auth.spf_helo,
        auth.dkim,
        &auth.dkim_domain,
        auth.dmarc,
        &auth.dmarc_policy,
        auth.arc,
        draft.disposition,
        draft.route_id,
        draft.action_kind,
        state,
        (state == InboundActionState::Pending).then_some(received_at),
        (state == InboundActionState::Done).then_some(received_at),
        &draft.note,
        draft.action_kind.stores_body(),
        instants::EPOCH,
    ]
    .into()
}

fn read_message(row: &mut Row) -> Result<InboundMessage> {
    Ok(InboundMessage {
        id: row.id()?,
        tenant_id: row.id()?,
        domain_id: row.id()?,
        domain: row.text()?,
        received_at: row.time()?,
        remote_address: row.text()?,
        helo: row.opt_text()?,
        tls_used: row.flag()?,
        envelope_from: row.text()?,
        envelope_to: row.text()?,
        subject: row.opt_text()?,
        size: row.int()?,
        auth: InboundAuthResults {
            spf: row.kind()?,
            spf_domain: row.opt_text()?,
            spf_helo: row.kind()?,
            dkim: row.kind()?,
            dkim_domain: row.opt_text()?,
            dmarc: row.kind()?,
            dmarc_policy: row.opt_text()?,
            arc: row.kind()?,
        },
        disposition: row.kind()?,
        route_id: row.opt_id()?,
        action_kind: row.kind()?,
        action_state: row.kind()?,
        action_attempts: row.int()?,
        action_next_attempt_at: row.opt_time()?,
        action_finished_at: row.opt_time()?,
        action_last_error: row.opt_text()?,
        action_note: row.opt_text()?,
        forward_message_id: row.opt_id()?,
        has_raw: row.flag()?,
        retry_generation: row.int()?,
    })
}

fn read_body(row: &mut Row) -> Result<StoredBody> {
    let raw = row.bytes()?;
    Ok(StoredBody::new(raw, row.opt_text()?))
}

fn add_filter<'a>(sql: &mut SqlBuilder<'a>, query: &'a InboundMessageQuery, dialect: Dialect) {
    let normalized = |text: &Option<String>| text.as_deref().map(text::normalize_name);
    sql.push("tenant_id = ")
        .bind(query.tenant_id)
        .and_if("domain_id = ", query.domain_id)
        .and_if("envelope_to = ", normalized(&query.recipient))
        .and_if("envelope_from = ", normalized(&query.sender))
        .and_if("route_id = ", query.route_id)
        .and_if("action_kind = ", query.action_kind)
        .and_if("action_state = ", query.action_state)
        .and_if("dmarc = ", query.dmarc)
        .and_if("received_at >= ", query.from)
        .and_if("received_at < ", query.to);
    if let Some(is_flagged) = query.dmarc_flagged {
        let wanted = if is_flagged { InboundDmarcDisposition::Flagged } else { InboundDmarcDisposition::None };
        sql.and("disposition = ", wanted);
    }

    if let Some(subject) = query.subject_contains.as_ref().filter(|subject| !subject.is_empty()) {
        let pattern = format!("%{}%", text::escape_like(subject));
        sql.and(&dialect.contains_ignoring_case("subject"), pattern).push(" ESCAPE '\\'");
    }
}

async fn retry_action(
    session: &mut Session,
    tenant_id: Uuid,
    id: Uuid,
    now: OffsetDateTime,
) -> Result<InboundRetryResult> {
    let find = format!(
        "SELECT action_kind, action_state, has_raw FROM inbound_message WHERE id = $1 AND tenant_id = $2{}",
        session.dialect().lock_rows()
    );
    let read = |row: &mut Row| Ok((row.kind::<InboundActionKind>()?, row.kind::<InboundActionState>()?, row.flag()?));
    let Some((kind, state, has_raw)) = session.record(&find, &values![id, tenant_id], read).await? else {
        return Ok(InboundRetryResult::NotFound);
    };
    if !kind.needs_delivery() || !has_raw {
        return Ok(InboundRetryResult::NotRetryable);
    }

    if state == InboundActionState::Pending {
        return Ok(InboundRetryResult::AlreadyPending);
    }

    let sql = "UPDATE inbound_message SET action_state = 0, action_attempts = 0, \
        retry_generation = retry_generation + 1, action_next_attempt_at = $2, action_finished_at = NULL, \
        action_note = CASE WHEN route_id IS NULL THEN action_note END, lease_owner = NULL, lease_until = $3 \
        WHERE id = $1";
    session.execute(sql, &values![id, now, instants::EPOCH]).await?;
    Ok(InboundRetryResult::Queued)
}

async fn finish_action(session: &mut Session, id: Uuid, owner: &str, outcome: &InboundActionOutcome) -> Result<bool> {
    let is_done = outcome.progress == InboundActionProgress::Done;
    let next_attempt_at = match outcome.progress {
        InboundActionProgress::RetryAt(at) => Some(at),
        InboundActionProgress::Done | InboundActionProgress::Failed => None,
    };
    let finished_at = next_attempt_at.is_none().then_some(outcome.at);
    let error = outcome.error.as_deref().filter(|_| !is_done).and_then(inbound_text::clean_error);
    let note = outcome.note.as_deref().filter(|_| is_done).and_then(inbound_text::clean_note);
    let mut sql = SqlBuilder::new("UPDATE inbound_message SET action_state = ");
    sql.bind(outcome.progress.state())
        .push(", action_next_attempt_at = ")
        .bind(next_attempt_at)
        .push(", action_finished_at = ")
        .bind(finished_at)
        .push(", action_last_error = ")
        .bind(error)
        .push(", lease_owner = NULL, lease_until = ")
        .bind(instants::EPOCH);
    if is_done {
        sql.push(", action_note = ").bind(note);
    }

    if let Some(forward_message_id) = outcome.forward_message_id {
        sql.push(", forward_message_id = ").bind(forward_message_id);
    }

    if outcome.free_body {
        sql.push(", has_raw = false");
    }

    sql.push(" WHERE id = ").bind(id).and("lease_owner = ", owner).and_if("claim_sequence = ", outcome.claim_token);
    Ok(session.execute(sql.sql(), sql.parameters()).await? > 0)
}

async fn delete_messages(
    session: &mut Session,
    ids: &[Uuid],
    settled_only: bool,
    delete_after: OffsetDateTime,
) -> Result<u64> {
    let mut sql = SqlBuilder::new("DELETE FROM inbound_message WHERE id IN ");
    sql.in_list(ids).push(if settled_only { " AND action_state <> 0 RETURNING id" } else { " RETURNING id" });
    let deleted = session.records(sql.sql(), sql.parameters(), Row::id).await?;
    if !deleted.is_empty() {
        delete_bodies(session, &deleted, delete_after).await?;
    }

    Ok(deleted.len() as u64)
}

async fn delete_bodies(session: &mut Session, message_ids: &[Uuid], delete_after: OffsetDateTime) -> Result<()> {
    let mut delete = SqlBuilder::new("DELETE FROM inbound_message_raw WHERE message_id IN ");
    delete.in_list(message_ids);
    let schedule = object_bodies::schedule_deletions(BodyKind::Inbound, delete_after, |sql| {
        sql.push("message_id IN ").in_list(message_ids);
    });
    session.execute_all(&[schedule, delete.build()]).await.map(drop)
}

fn name_duplicate(error: StorageError) -> StorageError {
    if !error.is_conflict() {
        return error;
    }

    StorageError::conflict("An inbound message with this id already exists.").caused_by(error)
}

#[derive(Debug, Clone)]
struct ExpiringRow {
    id: Uuid,
    received_at: OffsetDateTime,
    size: i64,
}

fn within_byte_budget(rows: &[ExpiringRow]) -> &[ExpiringRow] {
    let mut bytes = 0;
    let fitting = rows.iter().take_while(|row| {
        bytes += row.size;
        bytes <= MAX_BATCH_BYTES
    });
    let count = fitting.count().max(1).min(rows.len());
    &rows[..count]
}

enum Scope {
    Matching(InboundMessageQuery),
    OfDomain { domain_id: Uuid, before: OffsetDateTime },
    OfOtherDomains { after: Option<Uuid>, up_to: Option<Uuid>, except: Vec<Uuid>, before: OffsetDateTime },
}

fn scopes_of_other_domains(mut except: Vec<Uuid>, before: OffsetDateTime) -> Vec<Scope> {
    except.sort_unstable();
    let mut scopes = Vec::new();
    let mut after = None;
    while except.len() > MAX_EXCEPTIONS {
        let rest = except.split_off(MAX_EXCEPTIONS);
        let up_to = except.last().copied();
        scopes.push(Scope::OfOtherDomains { after, up_to, except, before });
        (after, except) = (up_to, rest);
    }

    scopes.push(Scope::OfOtherDomains { after, up_to: None, except, before });
    scopes
}

impl Scope {
    fn is_settled_only(&self) -> bool {
        !matches!(self, Self::Matching(_))
    }

    async fn next(
        &self,
        session: &mut Session,
        last: Option<(OffsetDateTime, Uuid)>,
        rows: usize,
    ) -> Result<Vec<ExpiringRow>> {
        let mut sql = SqlBuilder::new("SELECT id, received_at, size FROM inbound_message WHERE ");
        match self {
            Self::Matching(query) => add_filter(&mut sql, query, session.dialect()),
            Self::OfDomain { domain_id, before } => {
                sql.push("action_state <> 0 AND domain_id = ").bind(*domain_id).and("received_at < ", *before);
            }
            Self::OfOtherDomains { after, up_to, except, before } => {
                sql.push("action_state <> 0 AND received_at < ").bind(*before);
                sql.and_if("domain_id > ", *after).and_if("domain_id <= ", *up_to);
                if !except.is_empty() {
                    sql.push(" AND domain_id NOT IN ").in_list(except);
                }
            }
        }

        match (self, last) {
            (Self::Matching(_), last) => {
                sql.and_if("id > ", last.map(|(_, id)| id)).push(" ORDER BY id");
            }
            (_, Some((received_at, id))) => {
                sql.push(" AND (received_at, id) > (").bind(received_at).push(", ").bind(id);
                sql.push(") ORDER BY received_at, id");
            }
            (_, None) => {
                sql.push(" ORDER BY received_at, id");
            }
        }

        sql.push(" LIMIT ").bind(rows);
        let read = |row: &mut Row| Ok(ExpiringRow { id: row.id()?, received_at: row.time()?, size: row.int()? });
        session.records(sql.sql(), sql.parameters(), read).await
    }
}

enum ClaimScope {
    AnyTenant,
    Fairly(InboundClaimLimits),
    Gateway { link_id: Uuid, received_before: Option<OffsetDateTime> },
}

struct Claim {
    owner: String,
    max: usize,
    now: OffsetDateTime,
    until: OffsetDateTime,
    scope: ClaimScope,
}

impl Claim {
    async fn run(&self, session: &mut Session) -> Result<Vec<ClaimedInboundAction>> {
        let mut sql = SqlBuilder::new("UPDATE inbound_message SET lease_owner = ");
        sql.bind(&self.owner)
            .push(", lease_until = ")
            .bind(self.until)
            .push(", action_attempts = action_attempts + 1, claim_sequence = claim_sequence + 1 WHERE id IN ");
        let locks = session.dialect().lock_free_rows();
        match &self.scope {
            ClaimScope::AnyTenant => self.add_due_rows(&mut sql, PENDING, (None, None), locks),
            ClaimScope::Gateway { link_id, received_before } => {
                self.add_due_rows(&mut sql, PENDING_FOR_GATEWAY, (Some(*link_id), *received_before), locks);
            }
            ClaimScope::Fairly(limits) => {
                let ids = match session.dialect() {
                    Dialect::Postgres => self.pick_with_lateral_join(session, limits).await?,
                    Dialect::Sqlite => self.pick_tenant_by_tenant(session, limits).await?,
                };
                if ids.is_empty() {
                    return Ok(Vec::new());
                }

                sql.in_list(&ids).push(" AND action_state = 0").and("lease_until <= ", self.now);
            }
        }

        sql.push(&format!(" RETURNING {COLUMNS}, claim_sequence"));
        let read = |row: &mut Row| Ok((read_message(row)?, row.int()?));
        let mut claimed = session.records(sql.sql(), sql.parameters(), read).await?;
        claimed.sort_by_key(|(message, _)| (message.action_next_attempt_at, message.id));
        let ids: Vec<Uuid> = claimed.iter().map(|(message, _)| message.id).collect();
        let mut bodies = bodies_of(session, &ids).await?;
        Ok(claimed
            .into_iter()
            .map(|(message, claim_token)| {
                let raw = bodies.remove(&message.id);
                ClaimedInboundAction { message, raw, claim_token }
            })
            .collect())
    }

    fn add_due_rows(
        &self,
        sql: &mut SqlBuilder<'_>,
        pending: &str,
        (link_id, received_before): (Option<Uuid>, Option<OffsetDateTime>),
        locks: &str,
    ) {
        sql.push(&format!("(SELECT id FROM inbound_message WHERE transfer_switch_id IS NULL AND {pending}"))
            .and_if("route_id = ", link_id)
            .and_if("received_at < ", received_before)
            .and("action_next_attempt_at <= ", self.now)
            .and("lease_until <= ", self.now)
            .push(" ORDER BY action_next_attempt_at, id LIMIT ")
            .bind(self.max)
            .push(locks)
            .push(")");
    }

    async fn pick_with_lateral_join(&self, session: &mut Session, limits: &InboundClaimLimits) -> Result<Vec<Uuid>> {
        let mut sql = SqlBuilder::new(format!(
            "WITH RECURSIVE tenants(id) AS (\
             (SELECT tenant_id FROM inbound_message WHERE {PENDING} ORDER BY tenant_id LIMIT 1) UNION ALL \
             SELECT (SELECT tenant_id FROM inbound_message WHERE {PENDING} AND tenant_id > tenants.id \
             ORDER BY tenant_id LIMIT 1) FROM tenants WHERE tenants.id IS NOT NULL) \
             SELECT pick.id FROM (SELECT id FROM tenants WHERE id IS NOT NULL"
        ));
        if !limits.excluded_tenants.is_empty() {
            sql.push(" AND id <> ALL(CAST(")
                .bind(Value::list(limits.excluded_tenants.iter().copied()))
                .push(" AS uuid[]))");
        }

        sql.push(&format!(
            ") t CROSS JOIN LATERAL (SELECT i.id, i.action_next_attempt_at AS due FROM inbound_message i \
             WHERE i.tenant_id = t.id AND i.transfer_switch_id IS NULL AND {PENDING}"
        ))
        .and("i.action_next_attempt_at <= ", self.now)
        .and("i.lease_until <= ", self.now)
        .push(" ORDER BY i.action_next_attempt_at, i.id LIMIT greatest(0, least(CAST(")
        .bind(self.max)
        .push(" AS bigint)");
        if let Some(max_per_tenant) = limits.max_per_tenant {
            let (tenants, used): (Vec<Uuid>, Vec<usize>) = limits.slots_in_use.iter().unzip();
            sql.push(", CAST(")
                .bind(max_per_tenant)
                .push(" AS bigint) - coalesce((SELECT s.used FROM unnest(CAST(")
                .bind(Value::list(tenants))
                .push(" AS uuid[]), CAST(")
                .bind(Value::list(used))
                .push(" AS bigint[])) AS s(tenant, used) WHERE s.tenant = t.id), 0)");
        }

        sql.push(")) FOR UPDATE SKIP LOCKED) pick ORDER BY pick.due, pick.id LIMIT ").bind(self.max);
        session.records(sql.sql(), sql.parameters(), Row::id).await
    }

    async fn pick_tenant_by_tenant(&self, session: &mut Session, limits: &InboundClaimLimits) -> Result<Vec<Uuid>> {
        let find_due = format!(
            "SELECT action_next_attempt_at, id FROM inbound_message WHERE tenant_id = $1 AND {PENDING} \
             AND transfer_switch_id IS NULL AND action_next_attempt_at <= $2 AND lease_until <= $2 \
             ORDER BY action_next_attempt_at, id LIMIT $3"
        );
        let find_next = format!(
            "SELECT tenant_id FROM inbound_message WHERE {PENDING} AND tenant_id > $1 ORDER BY tenant_id LIMIT 1"
        );
        let mut due: Vec<(OffsetDateTime, Uuid)> = Vec::new();
        let mut last = Uuid::nil();
        while let Some(tenant_id) = session.record(&find_next, &values![last], Row::id).await? {
            last = tenant_id;
            let allowance = limits.allowance_of(tenant_id).min(self.max);
            if allowance == 0 || limits.excluded_tenants.contains(&tenant_id) {
                continue;
            }

            let read = |row: &mut Row| Ok((row.time()?, row.id()?));
            due.extend(session.records(&find_due, &values![tenant_id, self.now, allowance], read).await?);
        }

        due.sort_unstable();
        due.truncate(self.max);
        Ok(due.into_iter().map(|(_, id)| id).collect())
    }
}

async fn bodies_of(session: &mut Session, message_ids: &[Uuid]) -> Result<HashMap<Uuid, StoredBody>> {
    if message_ids.is_empty() {
        return Ok(HashMap::new());
    }

    let mut sql = SqlBuilder::new("SELECT message_id, raw, object_key FROM inbound_message_raw WHERE message_id IN ");
    sql.in_list(message_ids);
    let found = session.records(sql.sql(), sql.parameters(), |row| Ok((row.id()?, read_body(row)?))).await?;
    Ok(found.into_iter().collect())
}

#[cfg(test)]
mod tests;
