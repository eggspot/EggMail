pub mod reader;
pub mod sender;

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::{Mutex, PoisonError};

use eggmail_auth::dmarc::{DmarcEvaluation, DmarcRecord, DmarcStatus, ReportUri};
use eggmail_auth::reports::PublishedPolicy;
use eggmail_storage::instants::day_number;
use eggmail_storage::records::DmarcObservation;
use eggmail_storage::stores::config::ConfigStore;
use serde::{Deserialize, Serialize};
use time::OffsetDateTime;

use crate::error::Result;

pub const LOG_SOURCE: &str = "dmarc reports";
pub const REPORT_LOCAL_PART: &str = "dmarc";
const MOST_WAITING: usize = 50_000;
const SAVED_AT_ONCE: usize = 500;
const LONGEST_NAME: usize = 255;
const PASS: &str = "pass";
const FAIL: &str = "fail";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredPolicy {
    pub dkim_alignment: String,
    pub spf_alignment: String,
    pub policy: String,
    pub subdomain_policy: String,
    pub percentage: u8,
    #[serde(default)]
    pub failure_options: String,
    #[serde(default)]
    pub report_to: Vec<String>,
}

impl StoredPolicy {
    fn of_record(domain: &str, record: &DmarcRecord) -> Self {
        let report_to = record.aggregate_report_uris.iter().map(|uri| uri.uri.clone()).collect();
        Self { report_to, ..Self::of(&PublishedPolicy::of(domain, record)) }
    }

    pub fn of(policy: &PublishedPolicy) -> Self {
        Self {
            dkim_alignment: policy.dkim_alignment.tag().to_owned(),
            spf_alignment: policy.spf_alignment.tag().to_owned(),
            policy: policy.policy.name().to_owned(),
            subdomain_policy: policy.subdomain_policy.name().to_owned(),
            percentage: policy.percentage,
            failure_options: policy.failure_options.clone(),
            report_to: Vec::new(),
        }
    }
}

pub fn address_for(domain: &str) -> String {
    format!("{REPORT_LOCAL_PART}@{domain}")
}

#[derive(Default)]
pub struct DmarcObserver {
    waiting: Mutex<HashMap<DmarcObservation, i64>>,
}

impl DmarcObserver {
    pub fn note(&self, received_at: OffsetDateTime, client: IpAddr, sender_domain: &str, evaluation: &DmarcEvaluation) {
        let (Some(record), Some(policy_domain)) = (&evaluation.record, &evaluation.policy_domain) else {
            return;
        };
        let is_wanted = record.aggregate_report_uris.iter().any(ReportUri::is_mailbox);
        if !is_wanted || !matches!(evaluation.status, DmarcStatus::Pass | DmarcStatus::Fail) {
            return;
        }

        let result = |is_aligned: bool| if is_aligned { PASS } else { FAIL }.to_owned();
        let is_aligned = |alignment: &Option<eggmail_auth::dmarc::AlignmentResult>| {
            alignment.as_ref().is_some_and(|alignment| alignment.is_authenticated && alignment.is_aligned)
        };
        let observation = DmarcObservation {
            day: day_number(received_at),
            policy_domain: shortened(policy_domain),
            source: client.to_canonical().to_string(),
            header_from: shortened(&evaluation.from_domain),
            envelope_from: shortened(sender_domain),
            disposition: evaluation.disposition.name().to_owned(),
            dkim: result(is_aligned(&evaluation.dkim)),
            spf: result(is_aligned(&evaluation.spf)),
            policy_json: serde_json::to_string(&StoredPolicy::of_record(policy_domain, record)).unwrap_or_default(),
            message_count: 0,
        };
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        if waiting.len() < MOST_WAITING || waiting.contains_key(&observation) {
            *waiting.entry(observation).or_default() += 1;
        }
    }

    pub async fn save(&self, config: &ConfigStore) -> Result<()> {
        let waiting = std::mem::take(&mut *self.waiting.lock().unwrap_or_else(PoisonError::into_inner));
        if waiting.is_empty() {
            return Ok(());
        }

        let counted: Vec<DmarcObservation> = waiting
            .iter()
            .map(|(observation, count)| DmarcObservation { message_count: *count, ..observation.clone() })
            .collect();
        for (index, chunk) in counted.chunks(SAVED_AT_ONCE).enumerate() {
            if let Err(error) = config.count_dmarc_observations(chunk).await {
                self.put_back(&counted[index * SAVED_AT_ONCE..]);
                return Err(error.into());
            }
        }

        Ok(())
    }

    fn put_back(&self, unsaved: &[DmarcObservation]) {
        let mut waiting = self.waiting.lock().unwrap_or_else(PoisonError::into_inner);
        for observation in unsaved {
            let key = DmarcObservation { message_count: 0, ..observation.clone() };
            *waiting.entry(key).or_default() += observation.message_count;
        }
    }
}

fn shortened(name: &str) -> String {
    name.trim_end_matches('.').to_lowercase().chars().take(LONGEST_NAME).collect()
}
