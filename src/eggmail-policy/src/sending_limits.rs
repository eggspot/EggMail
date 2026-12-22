use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::Clock;
use eggmail_storage::records::{CounterScope, CounterWindow, SendingCounter};
use time::{Date, OffsetDateTime};
use uuid::Uuid;

use crate::warm_up;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LimitSet {
    pub per_hour: Option<i64>,
    pub per_day: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SendingLimitsOptions {
    pub global: LimitSet,
    pub tenant: LimitSet,
    pub sending_domain: LimitSet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitReached {
    pub scope: CounterScope,
    pub window: CounterWindow,
    pub reason: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendingDecision {
    Allowed { reserved_at: OffsetDateTime },
    Deferred { until: OffsetDateTime, limit: LimitReached },
    Rejected { limit: LimitReached },
}

impl SendingDecision {
    pub fn is_allowed(self) -> bool {
        matches!(self, Self::Allowed { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SendingUsage {
    pub scope: CounterScope,
    pub window: CounterWindow,
    pub used: i64,
    pub limit: Option<i64>,
    pub is_warm_up_limit: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CounterKey {
    scope: CounterScope,
    tenant_id: Uuid,
    domain: String,
    window: CounterWindow,
    window_index: i64,
}

#[derive(Debug, Default)]
struct Counter {
    value: i64,
    stored: i64,
}

struct Claim {
    key: CounterKey,
    limit: Option<i64>,
    is_warm_up_limit: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Windows {
    pub(crate) hour: i64,
    pub(crate) day: i64,
}

impl Windows {
    pub(crate) fn at(instant: OffsetDateTime) -> Self {
        let seconds = instant.unix_timestamp();
        Self {
            hour: seconds.div_euclid(length_of(CounterWindow::Hour)),
            day: seconds.div_euclid(length_of(CounterWindow::Day)),
        }
    }

    fn index_of(self, window: CounterWindow) -> i64 {
        match window {
            CounterWindow::Hour => self.hour,
            CounterWindow::Day => self.day,
        }
    }
}

pub struct SendingLimits {
    clock: Arc<dyn Clock>,
    options: SendingLimitsOptions,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    tenant_limits: HashMap<Uuid, LimitSet>,
    warm_up_starts: HashMap<String, Date>,
    counters: HashMap<CounterKey, Counter>,
    pruned_hour: i64,
}

impl SendingLimits {
    pub fn new(clock: Arc<dyn Clock>, options: SendingLimitsOptions) -> Arc<Self> {
        Arc::new(Self { clock, options, state: Mutex::default() })
    }

    pub fn set_tenant_limits(&self, tenant_id: Uuid, limits: LimitSet) {
        self.lock().tenant_limits.insert(tenant_id, limits);
    }

    pub fn clear_tenant_limits(&self, tenant_id: Uuid) {
        self.lock().tenant_limits.remove(&tenant_id);
    }

    pub fn start_warm_up(&self, sending_domain: &str, first_day: Date) {
        self.lock().warm_up_starts.insert(normalized(sending_domain), first_day);
    }

    pub fn stop_warm_up(&self, sending_domain: &str) {
        self.lock().warm_up_starts.remove(&normalized(sending_domain));
    }

    pub fn reserve(&self, tenant_id: Uuid, sending_domain: Option<&str>, messages: usize) -> SendingDecision {
        let now = self.clock.now();
        let messages = amount_of(messages);
        let mut state = self.lock();
        state.prune(Windows::at(now));
        let claims = self.claims(&state, tenant_id, sending_domain, now);
        let refused = claims.iter().find(|claim| {
            claim.limit.is_some_and(|limit| state.count(&claim.key).saturating_add(messages) > limit)
        });
        if let Some(Claim { key: CounterKey { scope, window, .. }, limit, is_warm_up_limit }) = refused {
            let never_fits = !is_warm_up_limit && limit.is_some_and(|limit| messages > limit);
            let limit = LimitReached { scope: *scope, window: *window, reason: reason_of(*scope, *window, never_fits) };
            return if never_fits {
                SendingDecision::Rejected { limit }
            } else {
                SendingDecision::Deferred { until: end_of_window(now, *window), limit }
            };
        }

        for claim in claims {
            state.counters.entry(claim.key).or_default().value += messages;
        }
        SendingDecision::Allowed { reserved_at: now }
    }

    pub fn release(
        &self,
        tenant_id: Uuid,
        sending_domain: Option<&str>,
        messages: usize,
        reserved_at: OffsetDateTime,
    ) {
        let messages = amount_of(messages);
        let mut state = self.lock();
        for claim in self.claims(&state, tenant_id, sending_domain, reserved_at) {
            if let Some(counter) = state.counters.get_mut(&claim.key) {
                counter.value = (counter.value - messages).max(0);
            }
        }
    }

    pub fn usage(&self, tenant_id: Uuid, sending_domain: Option<&str>) -> Vec<SendingUsage> {
        let state = self.lock();
        let claims = self.claims(&state, tenant_id, sending_domain, self.clock.now());
        claims
            .into_iter()
            .map(|claim| SendingUsage {
                scope: claim.key.scope,
                window: claim.key.window,
                used: state.count(&claim.key),
                limit: claim.limit,
                is_warm_up_limit: claim.is_warm_up_limit,
            })
            .collect()
    }

    pub fn tracked_counters(&self) -> usize {
        self.lock().counters.len()
    }

    pub(crate) fn take_changes(&self) -> Vec<SendingCounter> {
        let mut state = self.lock();
        let changed = state.counters.iter_mut().filter(|(_, counter)| counter.value != counter.stored);
        changed
            .map(|(key, counter)| {
                let count = counter.value - counter.stored;
                counter.stored = counter.value;
                key.to_record(count)
            })
            .collect()
    }

    pub(crate) fn give_back_changes(&self, changes: &[SendingCounter]) {
        let mut state = self.lock();
        for change in changes {
            if let Some(counter) = state.counters.get_mut(&CounterKey::of_record(change)) {
                counter.stored -= change.count;
            }
        }
    }

    pub(crate) fn absorb_stored(&self, stored: &[SendingCounter]) {
        let mut state = self.lock();
        for total in stored {
            let counter = state.counters.entry(CounterKey::of_record(total)).or_default();
            let earlier = counter.value;
            counter.value = (counter.value + total.count - counter.stored).max(0);
            counter.stored += counter.value - earlier;
        }
    }

    fn claims(
        &self,
        state: &State,
        tenant_id: Uuid,
        sending_domain: Option<&str>,
        at: OffsetDateTime,
    ) -> Vec<Claim> {
        let windows = Windows::at(at);
        let tenant_limits = state.tenant_limits.get(&tenant_id).unwrap_or(&self.options.tenant);
        let mut claims = Vec::with_capacity(6);
        add_claims(&mut claims, CounterScope::Global, Uuid::nil(), "", windows, &self.options.global);
        add_claims(&mut claims, CounterScope::Tenant, tenant_id, "", windows, tenant_limits);
        let Some(domain) = sending_domain.map(normalized).filter(|domain| !domain.is_empty()) else {
            return claims;
        };

        let mut limits = self.options.sending_domain;
        let warm_up_cap =
            state.warm_up_starts.get(&domain).and_then(|first_day| warm_up::daily_cap(*first_day, at.date()));
        let stricter_cap = warm_up_cap.filter(|cap| limits.per_day.is_none_or(|limit| *cap < limit));
        limits.per_day = stricter_cap.or(limits.per_day);
        add_claims(&mut claims, CounterScope::SendingDomain, Uuid::nil(), &domain, windows, &limits);
        if let Some(daily) = claims.last_mut() {
            daily.is_warm_up_limit = stricter_cap.is_some();
        }

        claims
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl State {
    fn count(&self, key: &CounterKey) -> i64 {
        self.counters.get(key).map_or(0, |counter| counter.value)
    }

    fn prune(&mut self, current: Windows) {
        if current.hour <= self.pruned_hour {
            return;
        }

        self.pruned_hour = current.hour;
        self.counters.retain(|key, _| key.window_index >= current.index_of(key.window) - 1);
    }
}

impl CounterKey {
    fn of_record(record: &SendingCounter) -> Self {
        Self {
            scope: record.scope,
            tenant_id: record.tenant_id,
            domain: record.domain.clone(),
            window: record.window,
            window_index: record.window_index,
        }
    }

    fn to_record(&self, count: i64) -> SendingCounter {
        SendingCounter {
            scope: self.scope,
            tenant_id: self.tenant_id,
            domain: self.domain.clone(),
            window: self.window,
            window_index: self.window_index,
            count,
        }
    }
}

fn add_claims(
    claims: &mut Vec<Claim>,
    scope: CounterScope,
    tenant_id: Uuid,
    domain: &str,
    windows: Windows,
    limits: &LimitSet,
) {
    for (window, limit) in [(CounterWindow::Hour, limits.per_hour), (CounterWindow::Day, limits.per_day)] {
        let window_index = windows.index_of(window);
        let key = CounterKey { scope, tenant_id, domain: domain.to_owned(), window, window_index };
        claims.push(Claim { key, limit, is_warm_up_limit: false });
    }
}

fn reason_of(scope: CounterScope, window: CounterWindow, never_fits: bool) -> &'static str {
    match (scope, window, never_fits) {
        (CounterScope::Global, _, true) => "global limit is zero or smaller than the request",
        (CounterScope::Tenant, _, true) => "tenant limit is zero or smaller than the request",
        (CounterScope::SendingDomain, _, true) => "sending domain limit is zero or smaller than the request",
        (CounterScope::Global, CounterWindow::Hour, false) => "global hourly limit reached",
        (CounterScope::Global, CounterWindow::Day, false) => "global daily limit reached",
        (CounterScope::Tenant, CounterWindow::Hour, false) => "tenant hourly limit reached",
        (CounterScope::Tenant, CounterWindow::Day, false) => "tenant daily limit reached",
        (CounterScope::SendingDomain, CounterWindow::Hour, false) => "sending domain hourly limit reached",
        (CounterScope::SendingDomain, CounterWindow::Day, false) => {
            "sending domain daily limit or warm-up cap reached"
        }
    }
}

const fn length_of(window: CounterWindow) -> i64 {
    match window {
        CounterWindow::Hour => 3_600,
        CounterWindow::Day => 86_400,
    }
}

fn end_of_window(now: OffsetDateTime, window: CounterWindow) -> OffsetDateTime {
    let into_window = now.unix_timestamp().rem_euclid(length_of(window));
    let start = now.replace_nanosecond(0).unwrap_or(now) - time::Duration::seconds(into_window);
    start + Duration::from_secs(length_of(window).unsigned_abs())
}

fn amount_of(messages: usize) -> i64 {
    i64::try_from(messages).unwrap_or(i64::MAX)
}

fn normalized(domain: &str) -> String {
    domain.trim().trim_end_matches('.').to_ascii_lowercase()
}
