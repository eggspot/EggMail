use time::OffsetDateTime;
use uuid::Uuid;

use super::ConfigStore;
use crate::engine::{Row, Statement, values};
use crate::error::Result;
use crate::records::{DmarcObservation, DmarcReport, DmarcReportRow, DmarcSource};
use crate::stores::stored;

const MAX_REPORTS: usize = 500;
const MAX_SOURCES: usize = 200;

impl ConfigStore {
    pub async fn add_dmarc_report(&self, report: &DmarcReport, rows: &[DmarcReportRow]) -> Result<bool> {
        self.write((report.clone(), rows.to_vec()), |session, (report, rows)| {
            Box::pin(async move {
                let known = "dmarc_report WHERE domain_id = $1 AND reporter = $2 AND report_name = $3";
                let key = values![report.domain_id, &report.reporter, &report.report_name];
                if stored::exists(session, known, &key).await? {
                    return Ok(false);
                }

                stored::insert(session, report).await?;
                stored::insert_all(session, rows).await?;
                Ok(true)
            })
        })
        .await
    }

    pub async fn dmarc_reports(&self, domain_id: Uuid, since: OffsetDateTime) -> Result<Vec<DmarcReport>> {
        let rest = "WHERE domain_id = $1 AND ends_at >= $2 ORDER BY begins_at DESC, id LIMIT $3";
        self.all(rest, values![domain_id, since, MAX_REPORTS].into()).await
    }

    pub async fn dmarc_report(&self, domain_id: Uuid, id: Uuid) -> Result<Option<DmarcReport>> {
        self.one("WHERE id = $1 AND domain_id = $2", values![id, domain_id].into()).await
    }

    pub async fn dmarc_report_rows(&self, report_id: Uuid) -> Result<Vec<DmarcReportRow>> {
        self.all("WHERE dmarc_report_id = $1 ORDER BY position", values![report_id].into()).await
    }

    pub async fn dmarc_sources(&self, domain_id: Uuid, since: OffsetDateTime) -> Result<Vec<DmarcSource>> {
        self.read((domain_id, since), |session, (domain_id, since)| {
            Box::pin(async move {
                let sql = "SELECT r.source, CAST(SUM(r.message_count) AS bigint), \
                    CAST(SUM(CASE WHEN r.dkim = 'pass' OR r.spf = 'pass' THEN r.message_count ELSE 0 END) AS bigint), \
                    CAST(SUM(CASE WHEN r.disposition <> 'none' THEN r.message_count ELSE 0 END) AS bigint) \
                    FROM dmarc_report_row r JOIN dmarc_report d ON d.id = r.dmarc_report_id \
                    WHERE d.domain_id = $1 AND d.ends_at >= $2 GROUP BY r.source ORDER BY 2 DESC, 1 LIMIT $3";
                let read = |row: &mut Row| {
                    Ok(DmarcSource {
                        source: row.text()?,
                        message_count: row.int()?,
                        passed: row.int()?,
                        refused: row.int()?,
                    })
                };
                session.records(sql, &values![*domain_id, *since, MAX_SOURCES], read).await
            })
        })
        .await
    }

    pub async fn delete_dmarc_reports_before(&self, before: OffsetDateTime) -> Result<u64> {
        self.write(before, |session, before| {
            Box::pin(async move {
                let rows = "DELETE FROM dmarc_report_row WHERE dmarc_report_id IN \
                    (SELECT id FROM dmarc_report WHERE ends_at < $1)";
                session.execute(rows, &values![*before]).await?;
                session.execute("DELETE FROM dmarc_report WHERE ends_at < $1", &values![*before]).await
            })
        })
        .await
    }

    pub async fn count_dmarc_observations(&self, observations: &[DmarcObservation]) -> Result<()> {
        self.write(observations.to_vec(), |session, observations| {
            Box::pin(async move {
                let sql = format!(
                    "{} ON CONFLICT (day, policy_domain, source, header_from, envelope_from, disposition, dkim, spf) \
                     DO UPDATE SET message_count = dmarc_observation.message_count + excluded.message_count, \
                     policy_json = excluded.policy_json",
                    stored::insert_sql::<DmarcObservation>()
                );
                let statements: Vec<Statement<'_>> = observations
                    .iter()
                    .map(|observation| Statement::new(sql.as_str(), stored::Stored::values(observation)))
                    .collect();
                session.execute_all(&statements).await.map(drop)
            })
        })
        .await
    }

    pub async fn dmarc_domains_to_report(&self, before_day: i64) -> Result<Vec<(i64, String)>> {
        self.read(before_day, |session, before_day| {
            Box::pin(async move {
                let sql = "SELECT DISTINCT day, policy_domain FROM dmarc_observation WHERE day < $1 \
                    ORDER BY day, policy_domain LIMIT $2";
                let read = |row: &mut Row| Ok((row.int()?, row.text()?));
                session.records(sql, &values![*before_day, MAX_REPORTS], read).await
            })
        })
        .await
    }

    pub async fn dmarc_observations(&self, day: i64, policy_domain: &str) -> Result<Vec<DmarcObservation>> {
        let rest = "WHERE day = $1 AND policy_domain = $2 ORDER BY source, header_from, envelope_from";
        self.all(rest, values![day, policy_domain.to_owned()].into()).await
    }

    pub async fn forget_dmarc_observations(&self, day: i64, policy_domain: &str) -> Result<u64> {
        let sql = "DELETE FROM dmarc_observation WHERE day = $1 AND policy_domain = $2";
        self.change(sql, values![day, policy_domain.to_owned()].into()).await
    }
}
