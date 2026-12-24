use std::collections::HashMap;
use std::sync::{MutexGuard, PoisonError};
use std::time::Duration;

use time::OffsetDateTime;
use uuid::Uuid;

use super::{CLAIM_COLUMNS, QueueStore, read_claimed};
use crate::engine::{Dialect, Part, Row, Session, SqlBuilder, Value, values};
use crate::error::Result;
use crate::records::{ClaimedDelivery, DeliveryShares};

const TENANTS_AT_ONCE: usize = 256;
const ROWS_PER_EQUAL_PART: usize = 2;
const DUE: &str = "transfer_switch_id IS NULL AND due_at <= $1 AND lease_until <= $1 AND expires_at > $1";

struct FairClaim {
    owner: String,
    max: usize,
    now: OffsetDateTime,
    until: OffsetDateTime,
    shares: DeliveryShares,
    after_tenant: Option<Uuid>,
}

struct DueRow {
    tenant_id: Uuid,
    due_at: OffsetDateTime,
    id: Uuid,
}

struct Candidates {
    rows: Vec<DueRow>,
    last_tenant: Option<Uuid>,
}

impl QueueStore {
    pub async fn claim_fairly(
        &self,
        owner: &str,
        max: usize,
        now: OffsetDateTime,
        lease: Duration,
        shares: DeliveryShares,
    ) -> Result<Vec<ClaimedDelivery>> {
        if max == 0 || self.shared.gate.is_closed() {
            return Ok(Vec::new());
        }

        let after_tenant = *self.lock_last_tenant();
        let claim = FairClaim { owner: owner.to_owned(), max, now, until: now + lease, shares, after_tenant };
        let (claimed, last_tenant) =
            self.shared.database.write(Part::Queue, claim, |session, claim| Box::pin(claim.run(session))).await?;
        *self.lock_last_tenant() = last_tenant;
        Ok(claimed)
    }

    fn lock_last_tenant(&self) -> MutexGuard<'_, Option<Uuid>> {
        self.last_tenant.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl FairClaim {
    async fn run(&self, session: &mut Session) -> Result<(Vec<ClaimedDelivery>, Option<Uuid>)> {
        let Candidates { rows, last_tenant } = self.candidates(session).await?;
        let ids = self.choose(rows);
        if ids.is_empty() {
            return Ok((Vec::new(), last_tenant));
        }

        let mut sql = SqlBuilder::new("UPDATE delivery_queue SET lease_owner = ");
        sql.bind(&self.owner)
            .push(", lease_until = ")
            .bind(self.until)
            .push(", possible_duplicate = possible_duplicate OR lease_owner IS NOT NULL WHERE id IN ")
            .in_list(&ids)
            .and("lease_until <= ", self.now)
            .push(&format!(" RETURNING {CLAIM_COLUMNS}"));
        let mut claimed = session.records(sql.sql(), sql.parameters(), read_claimed).await?;
        claimed.sort_by_key(|(due_at, delivery)| (*due_at, delivery.delivery_id));
        Ok((claimed.into_iter().map(|(_, delivery)| delivery).collect(), last_tenant))
    }

    async fn candidates(&self, session: &mut Session) -> Result<Candidates> {
        let oldest = self.oldest_due(session).await?;
        if oldest.len() <= self.max {
            return Ok(Candidates { rows: oldest, last_tenant: self.after_tenant });
        }

        let tenants = self.next_tenants(session).await?;
        let last_tenant = tenants.last().copied().filter(|_| tenants.len() == TENANTS_AT_ONCE);
        let places = self.places_of(&tenants);
        let rows = match session.dialect() {
            Dialect::Sqlite => self.oldest_tenant_by_tenant(session, &places).await?,
            Dialect::Postgres => self.oldest_with_lateral_join(session, &places).await?,
        };
        Ok(Candidates { rows: if rows.is_empty() { oldest } else { rows }, last_tenant })
    }

    async fn oldest_due(&self, session: &mut Session) -> Result<Vec<DueRow>> {
        let sql = format!(
            "SELECT tenant_id, due_at, id FROM delivery_queue WHERE {DUE} ORDER BY due_at, id LIMIT $2{}",
            session.dialect().lock_free_rows()
        );
        session.records(&sql, &values![self.now, self.max + 1], read_due).await
    }

    async fn next_tenants(&self, session: &mut Session) -> Result<Vec<Uuid>> {
        let Some(after) = self.after_tenant else {
            return tenants_from(session, ">=", Uuid::nil(), TENANTS_AT_ONCE).await;
        };
        let mut tenants = tenants_from(session, ">", after, TENANTS_AT_ONCE).await?;
        let missing = TENANTS_AT_ONCE - tenants.len();
        if missing > 0 {
            let first = tenants_from(session, ">=", Uuid::nil(), missing).await?;
            tenants.extend(first.into_iter().take_while(|tenant_id| *tenant_id <= after));
        }

        Ok(tenants)
    }

    fn places_of(&self, tenants: &[Uuid]) -> Vec<(Uuid, usize)> {
        let equal_part = self.max.div_ceil(tenants.len().max(1));
        let most = self.max.min(ROWS_PER_EQUAL_PART * equal_part);
        let places = tenants.iter().map(|tenant_id| (*tenant_id, self.shares.allowance_of(*tenant_id).min(most)));
        places.filter(|(_, places)| *places > 0).collect()
    }

    async fn oldest_tenant_by_tenant(&self, session: &mut Session, places: &[(Uuid, usize)]) -> Result<Vec<DueRow>> {
        let sql = format!(
            "SELECT tenant_id, due_at, id FROM delivery_queue WHERE tenant_id = $2 AND {DUE} \
             ORDER BY due_at, id LIMIT $3"
        );
        let mut rows = Vec::new();
        for (tenant_id, places) in places {
            rows.extend(session.records(&sql, &values![self.now, *tenant_id, *places], read_due).await?);
        }

        Ok(rows)
    }

    async fn oldest_with_lateral_join(&self, session: &mut Session, places: &[(Uuid, usize)]) -> Result<Vec<DueRow>> {
        let sql = format!(
            "SELECT t.id, pick.due_at, pick.id FROM unnest(CAST($2 AS uuid[]), CAST($3 AS bigint[])) AS t(id, places) \
             CROSS JOIN LATERAL (SELECT q.due_at, q.id FROM delivery_queue q WHERE q.tenant_id = t.id AND {DUE} \
             ORDER BY q.due_at, q.id LIMIT t.places FOR UPDATE SKIP LOCKED) pick"
        );
        let (tenants, places): (Vec<Uuid>, Vec<usize>) = places.iter().copied().unzip();
        session.records(&sql, &values![self.now, Value::list(tenants), Value::list(places)], read_due).await
    }

    fn choose(&self, rows: Vec<DueRow>) -> Vec<Uuid> {
        let mut by_tenant: HashMap<Uuid, Vec<(OffsetDateTime, Uuid)>> = HashMap::new();
        for DueRow { tenant_id, due_at, id } in rows {
            by_tenant.entry(tenant_id).or_default().push((due_at, id));
        }

        let mut ranked = Vec::new();
        for (tenant_id, mut waiting) in by_tenant {
            waiting.sort_unstable();
            waiting.truncate(self.shares.allowance_of(tenant_id));
            let running = self.shares.running_of(tenant_id);
            ranked.extend((running..).zip(waiting));
        }

        ranked.sort_unstable();
        ranked.truncate(self.max);
        ranked.into_iter().map(|(_, (_, id))| id).collect()
    }
}

async fn tenants_from(session: &mut Session, comparison: &str, start: Uuid, max: usize) -> Result<Vec<Uuid>> {
    let sql = format!(
        "WITH RECURSIVE tenants(id, number) AS (SELECT (SELECT tenant_id FROM delivery_queue \
         WHERE tenant_id {comparison} $1 ORDER BY tenant_id LIMIT 1), CAST(1 AS bigint) UNION ALL \
         SELECT (SELECT q.tenant_id FROM delivery_queue q WHERE q.tenant_id > tenants.id ORDER BY q.tenant_id LIMIT 1), \
         number + 1 FROM tenants WHERE tenants.id IS NOT NULL AND number < $2) \
         SELECT id FROM tenants WHERE id IS NOT NULL ORDER BY number"
    );
    session.records(&sql, &values![start, max], Row::id).await
}

fn read_due(row: &mut Row) -> Result<DueRow> {
    Ok(DueRow { tenant_id: row.id()?, due_at: row.time()?, id: row.id()? })
}
