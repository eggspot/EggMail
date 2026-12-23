use uuid::Uuid;

use super::ConfigStore;
use crate::cursors;
use crate::engine::{Row, SqlBuilder, values};
use crate::error::{Result, StorageError};
use crate::records::{DailyUsage, DomainBytes, HistoryDay, Page, UsageLevel, UsageQuery, UsageSnapshot};
use crate::stores::stored;

const MAX_PAGE_SIZE: usize = 1000;
const SAVED_AT_ONCE: usize = 500;

impl ConfigStore {
    pub async fn replace_history_usage(&self, day: i64, usage: &[DomainBytes]) -> Result<()> {
        let of_day = |usage: &DomainBytes| HistoryDay {
            day,
            tenant_id: usage.tenant_id,
            domain_id: usage.domain_id,
            bytes: usage.bytes,
        };
        self.write((day, usage.iter().map(of_day).collect::<Vec<_>>()), |session, (day, usage)| {
            Box::pin(async move {
                session.execute("DELETE FROM history_usage WHERE day = $1", &values![*day]).await?;
                stored::insert_all(session, usage).await
            })
        })
        .await
    }

    pub async fn history_usage(&self, tenant_ids: Option<&[Uuid]>, first_day: i64) -> Result<Vec<DomainBytes>> {
        self.read((tenant_ids.map(<[Uuid]>::to_vec), first_day), |session, (tenant_ids, first_day)| {
            Box::pin(async move {
                let mut sql = SqlBuilder::new(
                    "SELECT tenant_id, domain_id, CAST(SUM(bytes) AS bigint) FROM history_usage WHERE day >= ",
                );
                sql.bind(*first_day);
                if let Some(tenant_ids) = tenant_ids {
                    sql.push(" AND tenant_id IN ").in_list(tenant_ids);
                }

                sql.push(" GROUP BY tenant_id, domain_id ORDER BY tenant_id, domain_id");
                let read = |row: &mut Row| {
                    Ok(DomainBytes { tenant_id: row.id()?, domain_id: unless_nil(row.id()?), bytes: row.int()? })
                };
                session.records(sql.sql(), sql.parameters(), read).await
            })
        })
        .await
    }

    pub async fn save_usage_snapshots(&self, snapshots: &[UsageSnapshot]) -> Result<()> {
        for snapshots in snapshots.chunks(SAVED_AT_ONCE) {
            self.write(snapshots.to_vec(), |session, snapshots| Box::pin(stored::upsert_all(session, snapshots)))
                .await?;
        }

        Ok(())
    }

    pub async fn last_usage_day(&self) -> Result<Option<i64>> {
        self.read((), |session, ()| {
            Box::pin(async move {
                let of_a_domain = "SELECT day FROM usage_snapshot WHERE mailbox_id = $1 ORDER BY day DESC LIMIT 1";
                session.record(of_a_domain, &values![Uuid::nil()], Row::int).await
            })
        })
        .await
    }

    pub async fn daily_usage(&self, query: &UsageQuery) -> Result<Page<DailyUsage>> {
        let after = match &query.cursor {
            Some(cursor) => Some(position_of(cursor).ok_or_else(|| StorageError::invalid_input("Invalid cursor."))?),
            None => None,
        };
        let limit = query.limit.clamp(1, MAX_PAGE_SIZE);
        let found = self
            .read((query.clone(), after, limit), |session, (query, after, limit)| {
                Box::pin(async move {
                    let sql = daily_usage_sql(query, *after, *limit);
                    let level = query.level;
                    let read = move |row: &mut Row| read_daily_usage(row, level);
                    session.records(sql.sql(), sql.parameters(), read).await
                })
            })
            .await?;
        Ok(Page::of_rows(found, limit, cursor_of))
    }
}

type Position = (i64, [Uuid; 3]);

fn keys_of(level: UsageLevel) -> (&'static str, usize) {
    match level {
        UsageLevel::Tenant => ("day, tenant_id", 1),
        UsageLevel::Domain => ("day, tenant_id, domain_id", 2),
        UsageLevel::Mailbox => ("day, tenant_id, domain_id, mailbox_id", 3),
    }
}

fn daily_usage_sql(query: &UsageQuery, after: Option<Position>, limit: usize) -> SqlBuilder<'static> {
    let (keys, ids) = keys_of(query.level);
    let mut sql = SqlBuilder::new(format!(
        "SELECT {keys}, CAST(SUM(mailbox_bytes) AS bigint), CAST(SUM(inbound_bytes) AS bigint), \
         CAST(SUM(history_bytes) AS bigint), CAST(SUM(message_count) AS bigint), COUNT(CASE WHEN mailbox_id <> "
    ));
    sql.bind(Uuid::nil()).push(" THEN 1 END) FROM usage_snapshot WHERE day >= ").bind(query.first_day);
    sql.and("day <= ", query.last_day).and_if("tenant_id = ", query.tenant_id);
    if query.level == UsageLevel::Mailbox {
        sql.and("mailbox_id <> ", Uuid::nil());
    }

    if let Some((day, after)) = after {
        sql.push(" AND (").push(keys).push(") > (").bind(day);
        for id in &after[..ids] {
            sql.push(", ").bind(*id);
        }

        sql.push(")");
    }

    sql.push(" GROUP BY ").push(keys).push(" ORDER BY ").push(keys).push(" LIMIT ").bind(limit + 1);
    sql
}

fn read_daily_usage(row: &mut Row, level: UsageLevel) -> Result<DailyUsage> {
    Ok(DailyUsage {
        day: row.int()?,
        tenant_id: row.id()?,
        domain_id: if level >= UsageLevel::Domain { unless_nil(row.id()?) } else { None },
        mailbox_id: if level >= UsageLevel::Mailbox { unless_nil(row.id()?) } else { None },
        mailbox_bytes: row.int()?,
        inbound_bytes: row.int()?,
        history_bytes: row.int()?,
        message_count: row.int()?,
        mailbox_count: row.int()?,
    })
}

fn unless_nil(id: Uuid) -> Option<Uuid> {
    Some(id).filter(|id| !id.is_nil())
}

fn cursor_of(usage: &DailyUsage) -> String {
    let (domain_id, mailbox_id) = (usage.domain_id.unwrap_or_default(), usage.mailbox_id.unwrap_or_default());
    cursors::encode(&format!("{}:{}:{domain_id}:{mailbox_id}", usage.day, usage.tenant_id))
}

fn position_of(cursor: &str) -> Option<Position> {
    let decoded = cursors::decode(cursor)?;
    let (day, ids) = decoded.split_once(':')?;
    let ids: Vec<Uuid> = ids.split(':').map(|id| id.parse().ok()).collect::<Option<_>>()?;
    Some((day.parse().ok()?, ids.try_into().ok()?))
}
