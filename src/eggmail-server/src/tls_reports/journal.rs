use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::{LogLevel, MtaLog};
use eggmail_storage::records::TlsReportBucket;
use eggmail_storage::stores::config::ConfigStore;
use eggmail_tls::reporting::{DomainTotals, PolicyTotals, ReportLimits, TlsReportCollector};
use time::{Date, OffsetDateTime};
use tokio::sync::Mutex;
use uuid::Uuid;

use super::LOG_SOURCE;
use crate::error::{Result, ServerError};

pub const MAX_REPORT_AGE_DAYS: i64 = 7;
pub const COMPLETION_GRACE: Duration = Duration::from_secs(10 * 60);

#[derive(Debug, Clone, PartialEq)]
pub struct PendingReport {
    pub totals: DomainTotals,
    pub attempts: i64,
    bucket_ids: Vec<Uuid>,
}

impl PendingReport {
    pub fn bucket_count(&self) -> usize {
        self.bucket_ids.len()
    }
}

pub struct TlsReportJournal {
    collector: Arc<TlsReportCollector>,
    config: ConfigStore,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    flushing: Mutex<()>,
}

impl TlsReportJournal {
    pub fn new(
        collector: Arc<TlsReportCollector>,
        config: ConfigStore,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Self {
        Self { collector, config, clock, log, flushing: Mutex::new(()) }
    }

    pub async fn flush(&self) -> Result<usize> {
        let _only_one = self.flushing.lock().await;
        let collected = self.collector.drain_all();
        match self.write(&collected).await {
            Ok(()) => Ok(collected.len()),
            Err(error) => {
                collected.into_iter().for_each(|totals| self.collector.absorb(totals));
                Err(error)
            }
        }
    }

    pub async fn completed(&self, max_buckets: usize) -> Result<Vec<PendingReport>> {
        let today = day_number((self.clock.now() - COMPLETION_GRACE).date());
        let mut buckets = self.config.tls_report_buckets(today, max_buckets).await?;
        if buckets.len() >= max_buckets {
            leave_out_last_report(&mut buckets);
        }

        let first_reported_day = today - MAX_REPORT_AGE_DAYS;
        let (stale, current): (Vec<_>, Vec<_>) =
            buckets.into_iter().partition(|bucket| bucket.day < first_reported_day);
        self.drop_stale(&stale).await?;

        let mut reports = Vec::new();
        for buckets in current.chunk_by(|one, other| report_key(one) == report_key(other)) {
            reports.extend(self.merged(buckets).await?);
        }

        Ok(reports)
    }

    pub async fn complete(&self, report: &PendingReport) -> Result<()> {
        Ok(self.config.replace_tls_report_buckets(&report.bucket_ids, None).await?)
    }

    pub async fn retry_later(&self, report: &PendingReport) -> Result<()> {
        let merged = bucket_of(&report.totals, report.attempts + 1, self.clock.now())?;
        Ok(self.config.replace_tls_report_buckets(&report.bucket_ids, Some(&merged)).await?)
    }

    async fn write(&self, collected: &[DomainTotals]) -> Result<()> {
        let now = self.clock.now();
        let buckets: Vec<TlsReportBucket> =
            collected.iter().map(|totals| bucket_of(totals, 0, now)).collect::<Result<_>>()?;
        Ok(self.config.add_tls_report_buckets(&buckets).await?)
    }

    async fn drop_stale(&self, stale: &[TlsReportBucket]) -> Result<()> {
        if stale.is_empty() {
            return Ok(());
        }

        let text = format!("dropping {} TLS-RPT counter row(s) older than {MAX_REPORT_AGE_DAYS} days", stale.len());
        self.log.write(LogLevel::Information, LOG_SOURCE, &text, None);
        let ids: Vec<Uuid> = stale.iter().map(|bucket| bucket.id).collect();
        Ok(self.config.replace_tls_report_buckets(&ids, None).await?)
    }

    async fn merged(&self, buckets: &[TlsReportBucket]) -> Result<Option<PendingReport>> {
        let mut report: Option<PendingReport> = None;
        for bucket in buckets {
            match totals_of(bucket) {
                Ok(totals) => {
                    let report = report.get_or_insert_with(|| PendingReport {
                        totals: DomainTotals { policies: Vec::new(), ..totals.clone() },
                        attempts: 0,
                        bucket_ids: Vec::new(),
                    });
                    report.totals.absorb(totals.policies, &ReportLimits::default());
                    report.attempts = report.attempts.max(bucket.attempts);
                    report.bucket_ids.push(bucket.id);
                }
                Err(error) => {
                    let text = format!("dropping an unreadable TLS-RPT counter row for {}", bucket.policy_domain);
                    self.log.write(LogLevel::Warning, LOG_SOURCE, &text, Some(&error));
                    self.config.replace_tls_report_buckets(&[bucket.id], None).await?;
                }
            }
        }

        Ok(report)
    }
}

fn day_number(day: Date) -> i64 {
    (day - OffsetDateTime::UNIX_EPOCH.date()).whole_days()
}

fn report_key(bucket: &TlsReportBucket) -> (i64, &str) {
    (bucket.day, &bucket.policy_domain)
}

fn leave_out_last_report(buckets: &mut Vec<TlsReportBucket>) {
    let Some(last) = buckets.last() else {
        return;
    };
    let whole_reports = buckets.iter().position(|bucket| report_key(bucket) == report_key(last));
    if let Some(count @ 1..) = whole_reports {
        buckets.truncate(count);
    }
}

fn bucket_of(totals: &DomainTotals, attempts: i64, now: OffsetDateTime) -> Result<TlsReportBucket> {
    let data_json = serde_json::to_string(&totals.policies)
        .map_err(|error| ServerError::new("The TLS-RPT counters could not be written as JSON.").caused_by(error))?;
    Ok(TlsReportBucket {
        id: ids::new_id_at(now),
        day: day_number(totals.day),
        policy_domain: totals.domain.clone(),
        data_json,
        attempts,
        created_at: now,
    })
}

fn totals_of(bucket: &TlsReportBucket) -> serde_json::Result<DomainTotals> {
    let policies: Vec<PolicyTotals> = serde_json::from_str(&bucket.data_json)?;
    let day = OffsetDateTime::UNIX_EPOCH.date() + time::Duration::days(bucket.day);
    Ok(DomainTotals { domain: bucket.policy_domain.clone(), day, policies })
}
