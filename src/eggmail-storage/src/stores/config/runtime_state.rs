use std::collections::BTreeMap;

use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Session, SqlBuilder, Statement, values};
use crate::error::Result;
use crate::records::{CounterWindow, DomainRecordCheck, SendingCounter, TlsReportBucket};
use crate::stores::stored;

const ADD_COUNT: &str = "INSERT INTO sending_counter (scope, tenant_id, domain, window_kind, window_index, count) \
    VALUES ($1, $2, $3, $4, $5, $6) ON CONFLICT (scope, tenant_id, domain, window_kind, window_index) \
    DO UPDATE SET count = sending_counter.count + excluded.count";
const TAKE_COUNT: &str = "UPDATE sending_counter SET count = CASE WHEN count > $6 THEN count - $6 ELSE 0 END \
    WHERE scope = $1 AND tenant_id = $2 AND domain = $3 AND window_kind = $4 AND window_index = $5";

impl ConfigStore {
    pub async fn domain_record_checks(&self, domain_id: Uuid) -> Result<Vec<DomainRecordCheck>> {
        self.all("WHERE domain_id = $1 ORDER BY record_key", values![domain_id].into()).await
    }

    pub async fn replace_domain_record_checks(&self, domain_id: Uuid, checks: &[DomainRecordCheck]) -> Result<()> {
        let last_of_each_key: BTreeMap<&str, &DomainRecordCheck> =
            checks.iter().map(|check| (check.record_key.as_str(), check)).collect();
        let checks: Vec<DomainRecordCheck> = last_of_each_key
            .into_values()
            .map(|check| DomainRecordCheck { domain_id, ..check.clone() })
            .collect();
        self.write((domain_id, checks), |session, (domain_id, checks)| {
            Box::pin(async move {
                session.execute("DELETE FROM domain_record_check WHERE domain_id = $1", &values![*domain_id]).await?;
                stored::insert_all(session, checks).await
            })
        })
        .await
    }

    pub async fn add_tls_report_buckets(&self, buckets: &[TlsReportBucket]) -> Result<()> {
        if buckets.is_empty() {
            return Ok(());
        }

        self.write(buckets.to_vec(), |session, buckets| Box::pin(stored::insert_all(session, buckets))).await
    }

    pub async fn tls_report_buckets(&self, before_day: i64, max: usize) -> Result<Vec<TlsReportBucket>> {
        let rest = "WHERE day < $1 ORDER BY day, policy_domain, created_at, id LIMIT $2";
        self.all(rest, values![before_day, max].into()).await
    }

    pub async fn replace_tls_report_buckets(
        &self,
        removed: &[Uuid],
        replacement: Option<&TlsReportBucket>,
    ) -> Result<()> {
        self.write((removed.to_vec(), replacement.cloned()), |session, (removed, replacement)| {
            Box::pin(async move {
                if !removed.is_empty() {
                    let mut delete = SqlBuilder::new("DELETE FROM tls_rpt_bucket WHERE id IN ");
                    delete.in_list(removed);
                    session.execute(delete.sql(), delete.parameters()).await?;
                }

                match replacement {
                    Some(bucket) => stored::insert(session, bucket).await,
                    None => Ok(()),
                }
            })
        })
        .await
    }

    pub async fn sending_counters(&self, first_hour: i64, first_day: i64) -> Result<Vec<SendingCounter>> {
        let rest = "WHERE (window_kind = $1 AND window_index >= $2) OR (window_kind = $3 AND window_index >= $4) \
            ORDER BY scope, tenant_id, domain, window_kind, window_index";
        self.all(rest, values![CounterWindow::Hour, first_hour, CounterWindow::Day, first_day].into()).await
    }

    pub async fn add_sending_counters(
        &self,
        changes: &[SendingCounter],
        first_kept_hour: i64,
        first_kept_day: i64,
    ) -> Result<()> {
        self.write((merged(changes), first_kept_hour, first_kept_day), |session, (changes, hour, day)| {
            Box::pin(add_counters(session, changes, *hour, *day))
        })
        .await
    }
}

fn merged(changes: &[SendingCounter]) -> Vec<SendingCounter> {
    let mut counts = BTreeMap::new();
    for change in changes {
        let key = (change.scope, change.tenant_id, change.domain.as_str(), change.window, change.window_index);
        *counts.entry(key).or_insert(0) += change.count;
    }

    counts
        .into_iter()
        .filter(|(_, count)| *count != 0)
        .map(|((scope, tenant_id, domain, window, window_index), count)| SendingCounter {
            scope,
            tenant_id,
            domain: domain.to_owned(),
            window,
            window_index,
            count,
        })
        .collect()
}

async fn add_counters(session: &mut Session, changes: &[SendingCounter], hour: i64, day: i64) -> Result<()> {
    let mut statements: Vec<Statement<'_>> = changes
        .iter()
        .map(|change| {
            let SendingCounter { scope, tenant_id, domain, window, window_index, count } = change;
            let sql = if *count > 0 { ADD_COUNT } else { TAKE_COUNT };
            Statement::new(sql, values![*scope, *tenant_id, domain, *window, *window_index, count.abs()])
        })
        .collect();
    let prune = "DELETE FROM sending_counter WHERE (window_kind = $1 AND window_index < $2) \
        OR (window_kind = $3 AND window_index < $4)";
    statements.push(Statement::new(prune, values![CounterWindow::Hour, hour, CounterWindow::Day, day]));
    session.execute_all(&statements).await.map(drop)
}
