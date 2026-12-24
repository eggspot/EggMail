use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::Clock;
use time::OffsetDateTime;

use crate::invalid_option::InvalidOption;

const MAX_SHARED_HOSTS: usize = 4_096;
const REPORTS_PER_SWEEP: u32 = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum HealthKey {
    Route(String),
    MxHost(String),
}

impl HealthKey {
    pub fn route(name: &str) -> Self {
        Self::Route(name.to_ascii_lowercase())
    }

    pub fn mx_host(host: &str) -> Self {
        Self::MxHost(host.to_ascii_lowercase())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct RouteHealthOptions {
    pub failures_until_open: u32,
    pub cooldown: Duration,
    pub cooldown_multiplier: f64,
    pub max_cooldown: Duration,
    pub probe_timeout: Duration,
    pub idle_eviction: Duration,
    pub failures_stale_after: Duration,
    pub peers_ignored_after_success: Duration,
}

impl Default for RouteHealthOptions {
    fn default() -> Self {
        Self {
            failures_until_open: 5,
            cooldown: Duration::from_secs(5 * 60),
            cooldown_multiplier: 2.0,
            max_cooldown: Duration::from_secs(3_600),
            probe_timeout: Duration::from_secs(2 * 60),
            idle_eviction: Duration::from_secs(3_600),
            failures_stale_after: Duration::from_secs(10 * 60),
            peers_ignored_after_success: Duration::from_secs(2 * 60),
        }
    }
}

impl RouteHealthOptions {
    fn validate(&self) -> Result<(), InvalidOption> {
        InvalidOption::unless(self.failures_until_open >= 1, "a circuit needs at least one failure to open")?;
        InvalidOption::unless(
            !self.cooldown.is_zero() && self.cooldown_multiplier >= 1.0 && self.max_cooldown >= self.cooldown,
            "the circuit cooldown must be positive, must not shrink and must not exceed its maximum",
        )?;
        InvalidOption::unless(
            !self.probe_timeout.is_zero() && !self.idle_eviction.is_zero() && !self.failures_stale_after.is_zero(),
            "the circuit intervals must be positive",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admission {
    Allowed,
    Probe,
    Rejected { retry_at: OffsetDateTime },
}

impl Admission {
    pub fn is_rejected(self) -> bool {
        matches!(self, Self::Rejected { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CircuitState {
    Closed,
    Open { retry_at: OffsetDateTime },
    HalfOpen,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OpenedHost {
    pub(crate) host: String,
    pub(crate) retry_at: Duration,
    pub(crate) cooldown: Duration,
}

pub struct RouteHealth {
    clock: Arc<dyn Clock>,
    options: RouteHealthOptions,
    tracked: Mutex<Tracked>,
}

#[derive(Default)]
struct Tracked {
    targets: HashMap<HealthKey, Target>,
    shared: Option<Shared>,
    reports: u32,
}

#[derive(Default)]
struct Shared {
    opened: HashMap<String, (Duration, Duration)>,
    recent_successes: HashMap<HealthKey, Duration>,
}

struct Target {
    circuit: Circuit,
    failures: u32,
    failed_at: Duration,
}

#[derive(Clone, Copy)]
enum Circuit {
    Closed,
    Open { until: Duration, cooldown: Duration },
    Probing { since: Duration, cooldown: Duration },
}

impl RouteHealth {
    pub fn new(clock: Arc<dyn Clock>, options: RouteHealthOptions) -> Result<Arc<Self>, InvalidOption> {
        options.validate()?;
        Ok(Arc::new(Self { clock, options, tracked: Mutex::default() }))
    }

    pub fn admit(&self, key: &HealthKey) -> Admission {
        let now = self.clock.monotonic();
        let mut tracked = self.lock();
        let Some(target) = tracked.targets.get_mut(key) else {
            return Admission::Allowed;
        };

        let cooldown = match target.circuit {
            Circuit::Closed => return Admission::Allowed,
            Circuit::Open { cooldown, .. } | Circuit::Probing { cooldown, .. } => cooldown,
        };
        if let Some(blocked_until) = self.blocked_until(target.circuit, now) {
            return Admission::Rejected { retry_at: self.wall_time_of(blocked_until, now) };
        }

        target.circuit = Circuit::Probing { since: now, cooldown };
        Admission::Probe
    }

    pub fn unavailable_until(&self, key: &HealthKey) -> Option<OffsetDateTime> {
        let now = self.clock.monotonic();
        let circuit = self.lock().targets.get(key)?.circuit;
        self.blocked_until(circuit, now).map(|until| self.wall_time_of(until, now))
    }

    pub fn state(&self, key: &HealthKey) -> CircuitState {
        let now = self.clock.monotonic();
        match self.lock().targets.get(key).map(|target| target.circuit) {
            None | Some(Circuit::Closed) => CircuitState::Closed,
            Some(Circuit::Open { until, .. }) if now < until => {
                CircuitState::Open { retry_at: self.wall_time_of(until, now) }
            }
            Some(Circuit::Open { .. } | Circuit::Probing { .. }) => CircuitState::HalfOpen,
        }
    }

    pub fn tracked_targets(&self) -> usize {
        self.lock().targets.len()
    }

    pub fn report_success(&self, key: &HealthKey) {
        let now = self.clock.monotonic();
        let mut tracked = self.lock();
        tracked.targets.remove(key);
        if let Some(shared) = &mut tracked.shared {
            shared.remember_success(key, now);
        }

        self.sweep_sometimes(&mut tracked, now);
    }

    pub fn report_failure(&self, key: &HealthKey) {
        let now = self.clock.monotonic();
        let mut tracked = self.lock();
        let target = tracked.targets.entry(key.clone()).or_insert_with(|| Target::healthy(now));
        let reopened_for = match target.circuit {
            Circuit::Closed => {
                if now.saturating_sub(target.failed_at) > self.options.failures_stale_after {
                    target.failures = 0;
                }
                target.failures += 1;
                (target.failures >= self.options.failures_until_open).then_some(self.options.cooldown)
            }
            Circuit::Open { .. } => None,
            Circuit::Probing { cooldown, .. } => {
                Some(cooldown.mul_f64(self.options.cooldown_multiplier).min(self.options.max_cooldown))
            }
        };
        target.failed_at = now;
        if let Some(cooldown) = reopened_for {
            target.circuit = Circuit::Open { until: now + cooldown, cooldown };
            if let Some(shared) = &mut tracked.shared {
                shared.remember_opened(key, now + cooldown, cooldown);
            }
        }

        self.sweep_sometimes(&mut tracked, now);
    }

    pub(crate) fn share_opened_hosts(&self) {
        self.lock().shared.get_or_insert_default();
    }

    pub(crate) fn take_opened_hosts(&self) -> Vec<OpenedHost> {
        let mut tracked = self.lock();
        let taken = tracked.shared.as_mut().map(|shared| std::mem::take(&mut shared.opened)).unwrap_or_default();
        taken.into_iter().map(|(host, (retry_at, cooldown))| OpenedHost { host, retry_at, cooldown }).collect()
    }

    pub(crate) fn adopt_opened_host(&self, host: &str, valid_for: Duration, cooldown: Duration) {
        let key = HealthKey::mx_host(host);
        let now = self.clock.monotonic();
        let mut tracked = self.lock();
        let connected_recently = tracked
            .shared
            .as_ref()
            .and_then(|shared| shared.recent_successes.get(&key))
            .is_some_and(|at| now.saturating_sub(*at) < self.options.peers_ignored_after_success);
        if valid_for.is_zero() || connected_recently {
            return;
        }

        let until = now + valid_for.min(self.options.cooldown);
        let cooldown = cooldown.min(self.options.cooldown);
        let target = tracked.targets.entry(key).or_insert_with(|| Target::healthy(now));
        match target.circuit {
            Circuit::Closed => {
                target.failures = target.failures.max(self.options.failures_until_open);
                target.failed_at = now;
                target.circuit = Circuit::Open { until, cooldown };
            }
            Circuit::Open { until: own_until, cooldown: own_cooldown } if until > own_until => {
                target.circuit = Circuit::Open { until, cooldown: own_cooldown.max(cooldown) };
            }
            Circuit::Open { .. } | Circuit::Probing { .. } => {}
        }
    }

    fn blocked_until(&self, circuit: Circuit, now: Duration) -> Option<Duration> {
        let until = match circuit {
            Circuit::Closed => return None,
            Circuit::Open { until, .. } => until,
            Circuit::Probing { since, .. } => since + self.options.probe_timeout,
        };
        (now < until).then_some(until)
    }

    fn wall_time_of(&self, instant: Duration, now: Duration) -> OffsetDateTime {
        self.clock.now() + instant.saturating_sub(now)
    }

    fn sweep_sometimes(&self, tracked: &mut Tracked, now: Duration) {
        tracked.reports = tracked.reports.wrapping_add(1);
        if !tracked.reports.is_multiple_of(REPORTS_PER_SWEEP) {
            return;
        }

        tracked.targets.retain(|_, target| {
            !matches!(target.circuit, Circuit::Closed)
                || now.saturating_sub(target.failed_at) < self.options.idle_eviction
        });
        if let Some(shared) = &mut tracked.shared {
            let kept_for = self.options.peers_ignored_after_success;
            shared.recent_successes.retain(|_, at| now.saturating_sub(*at) < kept_for);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Tracked> {
        self.tracked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Shared {
    fn remember_success(&mut self, key: &HealthKey, now: Duration) {
        let is_host = matches!(key, HealthKey::MxHost(_));
        if is_host && (self.recent_successes.len() < MAX_SHARED_HOSTS || self.recent_successes.contains_key(key)) {
            self.recent_successes.insert(key.clone(), now);
        }
    }

    fn remember_opened(&mut self, key: &HealthKey, retry_at: Duration, cooldown: Duration) {
        if let HealthKey::MxHost(host) = key
            && (self.opened.len() < MAX_SHARED_HOSTS || self.opened.contains_key(host))
        {
            self.opened.insert(host.clone(), (retry_at, cooldown));
        }
    }
}

impl Target {
    fn healthy(now: Duration) -> Self {
        Self { circuit: Circuit::Closed, failures: 0, failed_at: now }
    }
}
