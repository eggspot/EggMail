use std::collections::HashSet;
use std::sync::{Arc, PoisonError, RwLock};

use eggmail_storage::records::RelayRoute;
use time::OffsetDateTime;

use crate::route_health::{HealthKey, RouteHealth};

pub const DIRECT_ROUTE_NAME: &str = "direct";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RouteResult {
    Delivered,
    ConnectTimeout,
    ConnectRefused,
    TemporaryReply,
    PermanentReply,
    TlsPolicyFailure,
    ConnectionDropped,
}

impl RouteResult {
    pub fn is_connect_failure(self) -> bool {
        matches!(self, Self::ConnectTimeout | Self::ConnectRefused)
    }
}

#[derive(Debug, Clone)]
pub enum RouteStep {
    Direct,
    Relay(Arc<RelayRoute>),
}

impl RouteStep {
    pub fn name(&self) -> &str {
        match self {
            Self::Direct => DIRECT_ROUTE_NAME,
            Self::Relay(relay) => &relay.name,
        }
    }

    pub fn health_key(&self) -> HealthKey {
        HealthKey::route(self.name())
    }
}

#[derive(Debug, Clone)]
pub struct RoutePlan {
    pub steps: Vec<RouteStep>,
    pub retry_not_before: Option<OffsetDateTime>,
}

pub struct RoutePlanner {
    health: Arc<RouteHealth>,
    relays: RwLock<Arc<Vec<PlannedRelay>>>,
}

struct PlannedRelay {
    relay: Arc<RelayRoute>,
    takes_every_domain: bool,
    domains: HashSet<String>,
    sending_domains: HashSet<String>,
    parent_suffixes: Vec<String>,
}

impl RoutePlanner {
    pub fn new(health: Arc<RouteHealth>) -> Self {
        Self { health, relays: RwLock::default() }
    }

    pub fn update_relays(&self, relays: Vec<RelayRoute>) {
        let mut planned: Vec<PlannedRelay> = relays
            .into_iter()
            .filter(|relay| relay.enabled)
            .map(PlannedRelay::new)
            .filter(PlannedRelay::takes_any_domain)
            .collect();
        planned.sort_by(|a, b| (a.relay.priority, &a.relay.name).cmp(&(b.relay.priority, &b.relay.name)));
        *self.relays.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(planned);
    }

    pub fn plan(&self, sending_domain: Option<&str>, recipient_domain: &str) -> RoutePlan {
        let domain = normalized(recipient_domain);
        let sending_domain = sending_domain.map(normalized);
        let relays = Arc::clone(&self.relays.read().unwrap_or_else(PoisonError::into_inner));
        let step_of = |planned: &PlannedRelay| RouteStep::Relay(Arc::clone(&planned.relay));
        let taking = || relays.iter().filter(|planned| planned.takes(&domain));
        let mut candidates: Vec<RouteStep> =
            taking().filter(|planned| planned.is_only_way_out_for(sending_domain.as_deref())).map(step_of).collect();
        let may_go_directly = candidates.is_empty();
        if may_go_directly {
            candidates.push(RouteStep::Direct);
            candidates.extend(taking().filter(|planned| planned.sending_domains.is_empty()).map(step_of));
        }

        let mut steps = Vec::new();
        let mut earliest_retry: Option<OffsetDateTime> = None;
        for step in candidates {
            match self.health.unavailable_until(&step.health_key()) {
                None => steps.push(step),
                Some(retry_at) => {
                    earliest_retry = Some(earliest_retry.map_or(retry_at, |earliest| earliest.min(retry_at)));
                }
            }
        }

        if steps.is_empty() && may_go_directly {
            steps.push(RouteStep::Direct);
        }

        let retry_not_before = earliest_retry.filter(|_| steps.is_empty());
        RoutePlan { steps, retry_not_before }
    }

    pub fn may_begin(&self, step: &RouteStep) -> bool {
        let is_rejected = self.health.admit(&step.health_key()).is_rejected();
        !is_rejected || matches!(step, RouteStep::Direct)
    }

    pub fn may_begin_mx_host(&self, host: &str) -> bool {
        !self.health.admit(&HealthKey::mx_host(host)).is_rejected()
    }

    pub fn report(&self, step: &RouteStep, result: RouteResult) {
        self.report_to_health(&step.health_key(), result);
    }

    pub fn report_mx_host(&self, host: &str, result: RouteResult) {
        self.report_to_health(&HealthKey::mx_host(host), result);
    }

    fn report_to_health(&self, key: &HealthKey, result: RouteResult) {
        match result {
            RouteResult::ConnectTimeout | RouteResult::ConnectRefused => self.health.report_failure(key),
            RouteResult::ConnectionDropped => {}
            RouteResult::Delivered
            | RouteResult::TemporaryReply
            | RouteResult::PermanentReply
            | RouteResult::TlsPolicyFailure => self.health.report_success(key),
        }
    }
}

impl PlannedRelay {
    fn new(relay: RelayRoute) -> Self {
        let mut takes_every_domain = false;
        let mut domains = HashSet::new();
        let mut parent_suffixes = Vec::new();
        for pattern in relay.domains.iter().map(|pattern| normalized(pattern)) {
            if pattern == "*" {
                takes_every_domain = true;
            } else if pattern.starts_with("*.") {
                parent_suffixes.push(pattern[1..].to_owned());
            } else if !pattern.is_empty() {
                domains.insert(pattern);
            }
        }

        let sending_domains = relay.sending_domains.iter().map(|domain| normalized(domain)).collect();
        Self { relay: Arc::new(relay), takes_every_domain, domains, sending_domains, parent_suffixes }
    }

    fn is_only_way_out_for(&self, sending_domain: Option<&str>) -> bool {
        sending_domain.is_some_and(|domain| self.sending_domains.contains(domain))
    }

    fn takes_any_domain(&self) -> bool {
        self.takes_every_domain || !self.domains.is_empty() || !self.parent_suffixes.is_empty()
    }

    fn takes(&self, domain: &str) -> bool {
        self.takes_every_domain
            || self.domains.contains(domain)
            || self.parent_suffixes.iter().any(|suffix| domain.len() > suffix.len() && domain.ends_with(suffix))
    }
}

fn normalized(domain: &str) -> String {
    domain.trim().trim_end_matches('.').to_ascii_lowercase()
}
