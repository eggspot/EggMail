use std::collections::BTreeMap;
use std::mem;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use eggmail_core::{Clock, host_names};
use time::Date;

use super::totals::{
    DomainTotals, FailedSession, PolicyTotals, ReportLimits, ReportedPolicy, absorb_policies, totals_of,
};

type DomainDays = BTreeMap<(Date, String), Vec<PolicyTotals>>;

pub struct TlsReportCollector {
    clock: Arc<dyn Clock>,
    limits: ReportLimits,
    domain_days: Mutex<DomainDays>,
    dropped_sessions: AtomicU64,
}

impl TlsReportCollector {
    pub fn new(clock: Arc<dyn Clock>, limits: ReportLimits) -> Self {
        Self { clock, limits, domain_days: Mutex::default(), dropped_sessions: AtomicU64::new(0) }
    }

    pub fn dropped_session_count(&self) -> u64 {
        self.dropped_sessions.load(Ordering::Relaxed)
    }

    pub fn record_success(&self, domain: &str, policy: &ReportedPolicy) {
        self.record(domain, policy, |totals| totals.successes += 1);
    }

    pub fn record_failure(&self, domain: &str, policy: &ReportedPolicy, session: FailedSession) {
        let session = FailedSession {
            mx_host: self.shortened(session.mx_host),
            information: session.information.map(|text| self.shortened(text)),
            ..session
        };
        self.record(domain, policy, |totals| totals.add_failure(session, &self.limits));
    }

    pub fn absorb(&self, totals: DomainTotals) {
        let mut domain_days = self.lock();
        let dropped = match self.policies_of(&mut domain_days, (totals.day, totals.domain)) {
            Some(policies) => absorb_policies(policies, totals.policies, &self.limits),
            None => totals.policies.iter().map(PolicyTotals::sessions).sum(),
        };
        self.dropped_sessions.fetch_add(dropped, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> Vec<DomainTotals> {
        in_report_order(self.lock().clone())
    }

    pub fn drain_completed_days(&self) -> Vec<DomainTotals> {
        let mut domain_days = self.lock();
        let unfinished = domain_days.split_off(&(self.today(), String::new()));
        in_report_order(mem::replace(&mut *domain_days, unfinished))
    }

    pub fn drain_all(&self) -> Vec<DomainTotals> {
        in_report_order(mem::take(&mut *self.lock()))
    }

    fn record(&self, domain: &str, policy: &ReportedPolicy, count: impl FnOnce(&mut PolicyTotals)) {
        let Some(domain) = host_names::normalize(domain) else {
            self.dropped_sessions.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let mut domain_days = self.lock();
        let policies = self.policies_of(&mut domain_days, (self.today(), domain));
        match policies.and_then(|policies| totals_of(policies, policy, &self.limits)) {
            Some(totals) => count(totals),
            None => {
                self.dropped_sessions.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    fn policies_of<'d>(&self, days: &'d mut DomainDays, key: (Date, String)) -> Option<&'d mut Vec<PolicyTotals>> {
        let has_room = days.len() < self.limits.domain_days || days.contains_key(&key);
        has_room.then(|| days.entry(key).or_default())
    }

    fn shortened(&self, mut text: String) -> String {
        text.truncate(text.floor_char_boundary(self.limits.text_length));
        text
    }

    fn today(&self) -> Date {
        self.clock.now().date()
    }

    fn lock(&self) -> MutexGuard<'_, DomainDays> {
        self.domain_days.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn in_report_order(domain_days: DomainDays) -> Vec<DomainTotals> {
    let mut all: Vec<DomainTotals> =
        domain_days.into_iter().map(|((day, domain), policies)| DomainTotals { domain, day, policies }).collect();
    all.iter_mut().flat_map(|totals| &mut totals.policies).for_each(PolicyTotals::sort_details);
    all
}
