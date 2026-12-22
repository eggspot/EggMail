use std::collections::{BTreeMap, HashMap};
use std::mem::{replace, take};
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eggmail_core::{Clock, ids};
use time::{Date, Duration, OffsetDateTime, UtcOffset};

use crate::dmarc::{AlignmentResult, DmarcEvaluation, DmarcInput, DmarcStatus, ReportUri};
use crate::reports::model::{
    AggregateReport, DkimReportResult, DkimReportStatus, PolicyOverride, PolicyOverrideReason, PublishedPolicy,
    ReportMetadata, ReportRecord, SpfReportResult,
};
use crate::spf::SpfIdentity;

const MAX_TEXT_LENGTH: usize = 255;
const MAX_DKIM_RESULTS: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectorOptions {
    pub organization_name: String,
    pub contact_email: String,
    pub extra_contact_info: Option<String>,
    pub max_records_per_report: usize,
    pub max_pending_reports: usize,
    pub collects_without_report_address: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Observation<'a> {
    pub received_at: OffsetDateTime,
    pub source_ip: IpAddr,
    pub input: &'a DmarcInput,
    pub evaluation: &'a DmarcEvaluation,
    pub spf_identity: SpfIdentity,
    pub envelope_to: Option<&'a str>,
    pub override_reasons: &'a [PolicyOverrideReason],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingReport {
    pub report: AggregateReport,
    pub destinations: Vec<ReportUri>,
}

pub struct AggregateCollector {
    clock: Arc<dyn Clock>,
    options: CollectorOptions,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    pending: BTreeMap<(Date, String), Bucket>,
    dropped_count: u64,
}

struct Bucket {
    policy: PublishedPolicy,
    destinations: Vec<ReportUri>,
    counts: HashMap<ReportRecord, u64>,
    dropped_count: u64,
}

impl Default for CollectorOptions {
    fn default() -> Self {
        Self {
            organization_name: "EggMail".to_owned(),
            contact_email: "postmaster@localhost".to_owned(),
            extra_contact_info: None,
            max_records_per_report: 10_000,
            max_pending_reports: 100_000,
            collects_without_report_address: false,
        }
    }
}

impl AggregateCollector {
    pub fn new(options: CollectorOptions, clock: Arc<dyn Clock>) -> Self {
        Self { clock, options, state: Mutex::default() }
    }

    pub fn pending_report_count(&self) -> usize {
        self.lock().pending.len()
    }

    pub fn dropped_observation_count(&self) -> u64 {
        self.lock().dropped_count
    }

    pub fn add(&self, observation: &Observation<'_>) -> bool {
        let evaluation = observation.evaluation;
        let (Some(record), Some(policy_domain)) = (&evaluation.record, &evaluation.policy_domain) else {
            return false;
        };
        let is_evaluated = matches!(evaluation.status, DmarcStatus::Pass | DmarcStatus::Fail);
        let is_wanted = self.options.collects_without_report_address
            || record.aggregate_report_uris.iter().any(ReportUri::is_mailbox);
        if !is_evaluated || !is_wanted {
            return false;
        }

        let row = row_of(observation);
        let key = (utc_day(observation.received_at), policy_domain.clone());
        let policy = PublishedPolicy::of(policy_domain, record);
        let destinations = record.aggregate_report_uris.clone();
        let mut state = self.lock();
        let State { pending, dropped_count } = &mut *state;
        if pending.len() >= self.options.max_pending_reports && !pending.contains_key(&key) {
            *dropped_count += 1;
            return false;
        }

        let bucket = pending.entry(key).or_insert_with(|| Bucket {
            policy: policy.clone(),
            destinations: Vec::new(),
            counts: HashMap::new(),
            dropped_count: 0,
        });
        bucket.policy = policy;
        bucket.destinations = destinations;
        if let Some(count) = bucket.counts.get_mut(&row) {
            *count += 1;
            return true;
        }

        if bucket.counts.len() >= self.options.max_records_per_report {
            bucket.dropped_count += 1;
            *dropped_count += 1;
            return false;
        }

        bucket.counts.insert(row, 1);
        true
    }

    pub fn drain_completed(&self) -> Vec<PendingReport> {
        self.drain_before(utc_day(self.clock.now()))
    }

    pub fn drain_before(&self, day: Date) -> Vec<PendingReport> {
        let drained = {
            let mut state = self.lock();
            let kept = state.pending.split_off(&(day, String::new()));
            replace(&mut state.pending, kept)
        };
        self.reports_of(drained)
    }

    pub fn drain_all(&self) -> Vec<PendingReport> {
        let drained = take(&mut self.lock().pending);
        self.reports_of(drained)
    }

    fn reports_of(&self, drained: BTreeMap<(Date, String), Bucket>) -> Vec<PendingReport> {
        drained
            .into_iter()
            .filter(|(_, bucket)| !bucket.counts.is_empty())
            .map(|((day, _), bucket)| self.report_of(day, bucket))
            .collect()
    }

    fn report_of(&self, day: Date, bucket: Bucket) -> PendingReport {
        let begin = day.midnight().assume_utc();
        let errors = match bucket.dropped_count {
            0 => Vec::new(),
            count => vec![format!("{count} messages are not included because the report reached its record limit")],
        };
        let metadata = ReportMetadata {
            organization_name: self.options.organization_name.clone(),
            contact_email: self.options.contact_email.clone(),
            extra_contact_info: self.options.extra_contact_info.clone(),
            report_id: format!("{}@{}", ids::compact(ids::new_id_at(begin)), bucket.policy.domain),
            begin,
            end: begin + Duration::DAY - Duration::SECOND,
            errors,
        };
        let mut records: Vec<ReportRecord> =
            bucket.counts.into_iter().map(|(row, count)| ReportRecord { count, ..row }).collect();
        records.sort_by(|first, second| second.count.cmp(&first.count).then_with(|| first.cmp(second)));
        PendingReport {
            report: AggregateReport { metadata, published_policy: bucket.policy, records },
            destinations: bucket.destinations,
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn row_of(observation: &Observation<'_>) -> ReportRecord {
    let Observation { input, evaluation, .. } = observation;
    let spf_domain = input.spf.domain.as_deref().map(plain_domain).filter(|domain| !domain.is_empty());
    ReportRecord {
        source_ip: observation.source_ip.to_canonical().to_string(),
        count: 0,
        header_from: evaluation.from_domain.clone(),
        envelope_from: spf_domain.clone().unwrap_or_else(|| evaluation.from_domain.clone()),
        envelope_to: observation.envelope_to.map(plain_domain).filter(|domain| !domain.is_empty()),
        disposition: evaluation.disposition,
        is_dkim_aligned: is_aligned(evaluation.dkim.as_ref()),
        is_spf_aligned: is_aligned(evaluation.spf.as_ref()),
        override_reasons: override_reasons(observation),
        dkim_results: dkim_results(input),
        spf_results: spf_domain
            .map(|domain| SpfReportResult { domain, identity: observation.spf_identity, status: input.spf.status })
            .into_iter()
            .collect(),
    }
}

fn is_aligned(result: Option<&AlignmentResult>) -> bool {
    result.is_some_and(|result| result.is_aligned)
}

fn override_reasons(observation: &Observation<'_>) -> Vec<PolicyOverrideReason> {
    let mut reasons = observation.override_reasons.to_vec();
    let is_explained = reasons.iter().any(|reason| reason.kind == PolicyOverride::SampledOut);
    if observation.evaluation.is_sampled_out && !is_explained {
        reasons.push(PolicyOverrideReason { kind: PolicyOverride::SampledOut, comment: None });
    }

    reasons
}

fn dkim_results(input: &DmarcInput) -> Vec<DkimReportResult> {
    let mut results: Vec<DkimReportResult> = input
        .dkim
        .iter()
        .map(|outcome| DkimReportResult {
            domain: plain_domain(&outcome.domain),
            selector: outcome.selector.as_deref().filter(|selector| !selector.is_empty()).map(shortened),
            status: if outcome.has_passed { DkimReportStatus::Pass } else { DkimReportStatus::Fail },
            human_result: None,
        })
        .filter(|result| !result.domain.is_empty())
        .collect();
    results.sort();
    results.dedup();
    results.truncate(MAX_DKIM_RESULTS);
    results
}

fn utc_day(time: OffsetDateTime) -> Date {
    time.to_offset(UtcOffset::UTC).date()
}

fn plain_domain(domain: &str) -> String {
    shortened(&domain.trim().trim_end_matches('.').to_lowercase())
}

fn shortened(text: &str) -> String {
    text.chars().take(MAX_TEXT_LENGTH).collect()
}
