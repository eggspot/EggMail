use std::cmp::Reverse;
use std::net::IpAddr;

use eggmail_dns::TlsaRecord;
use serde::{Deserialize, Serialize};
use time::Date;

use crate::dane;
use crate::failure::{PolicyType, TlsFailure};
use crate::mta_sts::{MtaStsPolicy, MxPattern};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReportedPolicy {
    pub policy_type: PolicyType,
    pub lines: Vec<String>,
    pub mx_hosts: Vec<String>,
}

impl ReportedPolicy {
    pub fn none() -> Self {
        Self { policy_type: PolicyType::NoPolicyFound, lines: Vec::new(), mx_hosts: Vec::new() }
    }

    pub fn mta_sts(policy: &MtaStsPolicy) -> Self {
        let mx_hosts = policy.mx_patterns.iter().map(MxPattern::as_str).map(str::to_owned).collect();
        Self { policy_type: PolicyType::Sts, lines: policy.lines.clone(), mx_hosts }
    }

    pub fn tlsa(name: &str, records: &[TlsaRecord]) -> Self {
        let lines = records.iter().map(|record| dane::presentation(name, record)).collect();
        Self { policy_type: PolicyType::Tlsa, lines, mx_hosts: Vec::new() }
    }

    fn is_same_policy(&self, other: &Self) -> bool {
        self.policy_type == other.policy_type && self.lines == other.lines
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedSession {
    pub failure: TlsFailure,
    pub mx_host: String,
    pub sending_address: Option<IpAddr>,
    pub receiving_address: Option<IpAddr>,
    pub information: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailureDetail {
    #[serde(flatten)]
    pub session: FailedSession,
    pub sessions: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PolicyTotals {
    pub policy: ReportedPolicy,
    pub successes: u64,
    pub failures: u64,
    pub failure_details: Vec<FailureDetail>,
    pub failures_without_detail: u64,
}

impl PolicyTotals {
    pub fn new(policy: ReportedPolicy) -> Self {
        Self { policy, successes: 0, failures: 0, failure_details: Vec::new(), failures_without_detail: 0 }
    }

    pub fn sessions(&self) -> u64 {
        self.successes + self.failures
    }

    pub(super) fn add_failure(&mut self, session: FailedSession, limits: &ReportLimits) {
        self.failures += 1;
        self.add_detail(FailureDetail { session, sessions: 1 }, limits);
    }

    fn add_detail(&mut self, added: FailureDetail, limits: &ReportLimits) {
        if let Some(detail) = self.failure_details.iter_mut().find(|detail| detail.session == added.session) {
            detail.sessions += added.sessions;
        } else if self.failure_details.len() < limits.failure_details_per_policy {
            self.failure_details.push(added);
        } else {
            self.failures_without_detail += added.sessions;
        }
    }

    fn absorb(&mut self, other: Self, limits: &ReportLimits) {
        self.successes += other.successes;
        self.failures += other.failures;
        self.failures_without_detail += other.failures_without_detail;
        for detail in other.failure_details {
            self.add_detail(detail, limits);
        }
    }

    pub(super) fn sort_details(&mut self) {
        self.failure_details.sort_by_key(|detail| (Reverse(detail.sessions), detail.session.failure));
    }
}

#[derive(Debug, Clone)]
pub struct ReportLimits {
    pub domain_days: usize,
    pub policies_per_domain: usize,
    pub failure_details_per_policy: usize,
    pub text_length: usize,
}

impl Default for ReportLimits {
    fn default() -> Self {
        Self { domain_days: 100_000, policies_per_domain: 16, failure_details_per_policy: 500, text_length: 256 }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DomainTotals {
    pub domain: String,
    pub day: Date,
    pub policies: Vec<PolicyTotals>,
}

impl DomainTotals {
    pub fn absorb(&mut self, policies: Vec<PolicyTotals>, limits: &ReportLimits) {
        absorb_policies(&mut self.policies, policies, limits);
        self.policies.iter_mut().for_each(PolicyTotals::sort_details);
    }
}

pub(super) fn absorb_policies(into: &mut Vec<PolicyTotals>, added: Vec<PolicyTotals>, limits: &ReportLimits) -> u64 {
    let mut dropped_sessions = 0;
    for totals in added {
        match totals_of(into, &totals.policy, limits) {
            Some(known) => known.absorb(totals, limits),
            None => dropped_sessions += totals.sessions(),
        }
    }

    dropped_sessions
}

pub(super) fn totals_of<'t>(
    totals: &'t mut Vec<PolicyTotals>,
    policy: &ReportedPolicy,
    limits: &ReportLimits,
) -> Option<&'t mut PolicyTotals> {
    let known = totals.iter().position(|totals| totals.policy.is_same_policy(policy));
    let index = known.unwrap_or(totals.len());
    if known.is_none() {
        if totals.len() >= limits.policies_per_domain {
            return None;
        }

        totals.push(PolicyTotals::new(policy.clone()));
    }

    totals.get_mut(index)
}
