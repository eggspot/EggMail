use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::Clock;

use crate::invalid_option::InvalidOption;

const MAX_SHARED_SLOWDOWNS: usize = 4_096;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThrottleLimits {
    pub connections: u32,
    pub messages_per_minute: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ThrottleOptions {
    pub ceiling: ThrottleLimits,
    pub initial: ThrottleLimits,
    pub floor: ThrottleLimits,
    pub burst: Duration,
    pub successes_per_increase: u32,
    pub decrease_factor: f64,
    pub rate_increase_share: f64,
    pub cooldown: Duration,
    pub failures_per_decrease: u32,
    pub failure_window: Duration,
    pub connection_retry_hint: Duration,
    pub idle_eviction: Duration,
    pub sweep_interval: Duration,
    pub max_tracked_destinations: usize,
}

impl Default for ThrottleOptions {
    fn default() -> Self {
        Self {
            ceiling: ThrottleLimits { connections: 20, messages_per_minute: 600.0 },
            initial: ThrottleLimits { connections: 5, messages_per_minute: 120.0 },
            floor: ThrottleLimits { connections: 1, messages_per_minute: 6.0 },
            burst: Duration::from_secs(10),
            successes_per_increase: 20,
            decrease_factor: 0.5,
            rate_increase_share: 0.1,
            cooldown: Duration::from_secs(60),
            failures_per_decrease: 3,
            failure_window: Duration::from_secs(30),
            connection_retry_hint: Duration::from_secs(1),
            idle_eviction: Duration::from_secs(15 * 60),
            sweep_interval: Duration::from_secs(60),
            max_tracked_destinations: 100_000,
        }
    }
}

impl ThrottleOptions {
    fn validate(&self) -> Result<(), InvalidOption> {
        let Self { ceiling, initial, floor, .. } = self;
        InvalidOption::unless(
            ceiling.connections >= 1 && ceiling.messages_per_minute > 0.0,
            "the throttle ceilings must be positive",
        )?;
        InvalidOption::unless(
            floor.connections >= 1 && initial.connections >= floor.connections,
            "the initial connections of the throttle must be at least its lowest connection limit",
        )?;
        InvalidOption::unless(
            floor.messages_per_minute > 0.0 && initial.messages_per_minute >= floor.messages_per_minute,
            "the initial rate of the throttle must be at least its lowest rate",
        )?;
        InvalidOption::unless(
            !self.burst.is_zero()
                && self.successes_per_increase >= 1
                && self.decrease_factor > 0.0
                && self.decrease_factor < 1.0
                && self.rate_increase_share > 0.0
                && self.failures_per_decrease >= 1
                && self.max_tracked_destinations >= 1,
            "a throttle option is out of range",
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThrottleSignal {
    Success,
    Throttled,
    ConnectionFailure,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThrottleDenial {
    ConnectionLimit,
    RateLimit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Throttled {
    pub denial: ThrottleDenial,
    pub retry_after: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplicaShare {
    pub index: u32,
    pub count: u32,
}

impl ReplicaShare {
    pub const ALONE: Self = Self { index: 0, count: 1 };

    fn of(self, whole: ThrottleLimits) -> ThrottleLimits {
        let takes_one_of_the_rest = self.index < whole.connections % self.count;
        ThrottleLimits {
            connections: (whole.connections / self.count + u32::from(takes_one_of_the_rest)).max(1),
            messages_per_minute: self.rate_of(whole.messages_per_minute),
        }
    }

    fn rate_of(self, whole: f64) -> f64 {
        whole / f64::from(self.count)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThrottleSnapshot {
    pub connections_in_use: u32,
    pub limits: ThrottleLimits,
    pub ceiling: ThrottleLimits,
    pub available_messages: f64,
}

impl ThrottleSnapshot {
    pub fn is_slowed_down(&self) -> bool {
        self.limits.connections < self.ceiling.connections
            || self.limits.messages_per_minute < self.ceiling.messages_per_minute
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Slowdown {
    pub(crate) destination: String,
    pub(crate) happened_at: Duration,
}

pub struct ThrottleLease {
    throttle: Arc<DestinationThrottle>,
    destination: String,
}

impl ThrottleLease {
    pub fn report(&self, signal: ThrottleSignal) {
        self.throttle.report(&self.destination, signal);
    }
}

impl Drop for ThrottleLease {
    fn drop(&mut self) {
        let now = self.throttle.clock.monotonic();
        if let Some(destination) = self.throttle.lock().destinations.get_mut(&self.destination) {
            destination.connections_in_use -= 1;
            destination.touched_at = now;
        }
    }
}

pub struct DestinationThrottle {
    clock: Arc<dyn Clock>,
    options: ThrottleOptions,
    tracked: Mutex<Tracked>,
}

struct Tracked {
    destinations: HashMap<String, Destination>,
    share: ReplicaShare,
    ceiling: ThrottleLimits,
    swept_at: Duration,
    unshared_slowdowns: Option<HashMap<String, Duration>>,
}

struct Destination {
    connections_in_use: u32,
    connection_limit: u32,
    share_of_connection_ceiling: f64,
    rate: f64,
    available_messages: f64,
    refilled_at: Duration,
    success_streak: u32,
    slowed_down_at: Option<Duration>,
    failures: u32,
    failure_window_started: Duration,
    touched_at: Duration,
}

impl DestinationThrottle {
    pub fn new(clock: Arc<dyn Clock>, options: ThrottleOptions) -> Result<Arc<Self>, InvalidOption> {
        options.validate()?;
        let tracked = Tracked {
            destinations: HashMap::new(),
            share: ReplicaShare::ALONE,
            ceiling: options.ceiling,
            swept_at: clock.monotonic(),
            unshared_slowdowns: None,
        };
        Ok(Arc::new(Self { clock, options, tracked: Mutex::new(tracked) }))
    }

    pub fn acquire(self: &Arc<Self>, destination: &str) -> Result<ThrottleLease, Throttled> {
        let name = destination.to_ascii_lowercase();
        let now = self.clock.monotonic();
        let mut tracked = self.lock();
        if now.saturating_sub(tracked.swept_at) >= self.options.sweep_interval {
            self.evict_idle(&mut tracked, now);
        }

        let destination = self.destination(&mut tracked, &name, now);
        destination.touched_at = now;
        destination.refill(now, self.options.burst);
        if destination.connections_in_use >= destination.connection_limit {
            let retry_after = self.options.connection_retry_hint;
            return Err(Throttled { denial: ThrottleDenial::ConnectionLimit, retry_after });
        }

        if destination.available_messages < 1.0 {
            let retry_after = destination.time_until_next_message();
            return Err(Throttled { denial: ThrottleDenial::RateLimit, retry_after });
        }

        destination.available_messages -= 1.0;
        destination.connections_in_use += 1;
        drop(tracked);
        Ok(ThrottleLease { throttle: Arc::clone(self), destination: name })
    }

    pub fn report(&self, destination: &str, signal: ThrottleSignal) {
        let name = destination.to_ascii_lowercase();
        let now = self.clock.monotonic();
        let mut tracked = self.lock();
        let ceiling = tracked.ceiling;
        let destination = self.destination(&mut tracked, &name, now);
        destination.touched_at = now;
        let must_slow_down = match signal {
            ThrottleSignal::Success => {
                self.count_success(destination, ceiling, now);
                false
            }
            ThrottleSignal::Throttled => true,
            ThrottleSignal::ConnectionFailure => self.completes_a_burst_of_failures(destination, now),
        };
        if signal != ThrottleSignal::Success {
            destination.success_streak = 0;
        }

        if must_slow_down && self.slow_down(&mut tracked, &name, now) {
            tracked.remember_for_peers(name, now);
        }
    }

    pub fn share(&self) -> ReplicaShare {
        self.lock().share
    }

    pub fn snapshot(&self, destination: &str) -> Option<ThrottleSnapshot> {
        let now = self.clock.monotonic();
        let mut tracked = self.lock();
        let ceiling = tracked.ceiling;
        let destination = tracked.destinations.get_mut(&destination.to_ascii_lowercase())?;
        destination.refill(now, self.options.burst);
        Some(ThrottleSnapshot {
            connections_in_use: destination.connections_in_use,
            limits: ThrottleLimits {
                connections: destination.connection_limit,
                messages_per_minute: destination.rate,
            },
            ceiling,
            available_messages: destination.available_messages,
        })
    }

    pub fn tracked_destinations(&self) -> usize {
        self.lock().destinations.len()
    }

    pub(crate) fn share_slowdowns(&self) {
        self.lock().unshared_slowdowns.get_or_insert_default();
    }

    pub(crate) fn take_slowdowns(&self) -> Vec<Slowdown> {
        let taken = self.lock().unshared_slowdowns.as_mut().map(std::mem::take).unwrap_or_default();
        taken.into_iter().map(|(destination, happened_at)| Slowdown { destination, happened_at }).collect()
    }

    pub(crate) fn slow_down_for_peer(&self, destination: &str) {
        let name = destination.to_ascii_lowercase();
        let now = self.clock.monotonic();
        let mut tracked = self.lock();
        let destination = self.destination(&mut tracked, &name, now);
        destination.touched_at = now;
        destination.success_streak = 0;
        self.slow_down(&mut tracked, &name, now);
    }

    pub(crate) fn set_share(&self, share: ReplicaShare) {
        let mut tracked = self.lock();
        if tracked.share == share {
            return;
        }

        let earlier = tracked.ceiling;
        let ceiling = share.of(self.options.ceiling);
        tracked.share = share;
        tracked.ceiling = ceiling;
        let floor = self.floor(share, ceiling);
        for destination in tracked.destinations.values_mut() {
            let connections = destination.share_of_connection_ceiling * f64::from(ceiling.connections);
            destination.connection_limit = (connections.round() as u32).clamp(floor.connections, ceiling.connections);
            destination.rate = (destination.rate * ceiling.messages_per_minute / earlier.messages_per_minute)
                .clamp(floor.messages_per_minute, ceiling.messages_per_minute);
            destination.trim_to_burst(self.options.burst);
        }
    }

    fn destination<'a>(&self, tracked: &'a mut Tracked, name: &str, now: Duration) -> &'a mut Destination {
        let is_new = !tracked.destinations.contains_key(name);
        if is_new && tracked.destinations.len() >= self.options.max_tracked_destinations {
            tracked.destinations.retain(|_, destination| destination.connections_in_use > 0);
        }

        let (share, ceiling) = (tracked.share, tracked.ceiling);
        tracked.destinations.entry(name.to_owned()).or_insert_with(|| {
            let floor = self.floor(share, ceiling);
            let initial = &self.options.initial;
            let connections = initial.connections.div_ceil(share.count).clamp(floor.connections, ceiling.connections);
            let rate = share
                .rate_of(initial.messages_per_minute)
                .clamp(floor.messages_per_minute, ceiling.messages_per_minute);
            Destination {
                connections_in_use: 0,
                connection_limit: connections,
                share_of_connection_ceiling: f64::from(connections) / f64::from(ceiling.connections),
                rate,
                available_messages: burst_capacity(rate, self.options.burst),
                refilled_at: now,
                success_streak: 0,
                slowed_down_at: None,
                failures: 0,
                failure_window_started: now,
                touched_at: now,
            }
        })
    }

    fn floor(&self, share: ReplicaShare, ceiling: ThrottleLimits) -> ThrottleLimits {
        let floor = &self.options.floor;
        ThrottleLimits {
            connections: floor.connections.min(ceiling.connections),
            messages_per_minute: share.rate_of(floor.messages_per_minute).min(ceiling.messages_per_minute),
        }
    }

    fn count_success(&self, destination: &mut Destination, ceiling: ThrottleLimits, now: Duration) {
        destination.failures = 0;
        destination.success_streak = destination.success_streak.saturating_add(1);
        if destination.success_streak < self.options.successes_per_increase || self.is_cooling_down(destination, now) {
            return;
        }

        destination.success_streak = 0;
        destination.set_connection_limit((destination.connection_limit + 1).min(ceiling.connections), ceiling);
        let step = (ceiling.messages_per_minute * self.options.rate_increase_share).max(1.0);
        destination.rate = (destination.rate + step).min(ceiling.messages_per_minute);
    }

    fn completes_a_burst_of_failures(&self, destination: &mut Destination, now: Duration) -> bool {
        let window_is_over =
            now.saturating_sub(destination.failure_window_started) > self.options.failure_window;
        if destination.failures == 0 || window_is_over {
            destination.failures = 0;
            destination.failure_window_started = now;
        }

        destination.failures += 1;
        let is_burst = destination.failures >= self.options.failures_per_decrease;
        if is_burst {
            destination.failures = 0;
        }

        is_burst
    }

    fn slow_down(&self, tracked: &mut Tracked, name: &str, now: Duration) -> bool {
        let ceiling = tracked.ceiling;
        let floor = self.floor(tracked.share, ceiling);
        let destination = self.destination(tracked, name, now);
        if self.is_cooling_down(destination, now) {
            return false;
        }

        destination.refill(now, self.options.burst);
        let factor = self.options.decrease_factor;
        let connections = (f64::from(destination.connection_limit) * factor) as u32;
        destination.set_connection_limit(connections.max(floor.connections), ceiling);
        destination.rate = (destination.rate * factor).max(floor.messages_per_minute);
        destination.trim_to_burst(self.options.burst);
        destination.slowed_down_at = Some(now);
        true
    }

    fn is_cooling_down(&self, destination: &Destination, now: Duration) -> bool {
        destination.slowed_down_at.is_some_and(|since| now.saturating_sub(since) < self.options.cooldown)
    }

    fn evict_idle(&self, tracked: &mut Tracked, now: Duration) {
        tracked.swept_at = now;
        tracked.destinations.retain(|_, destination| {
            destination.connections_in_use > 0
                || now.saturating_sub(destination.touched_at) < self.options.idle_eviction
        });
    }

    fn lock(&self) -> MutexGuard<'_, Tracked> {
        self.tracked.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Tracked {
    fn remember_for_peers(&mut self, destination: String, now: Duration) {
        if let Some(slowdowns) = &mut self.unshared_slowdowns
            && (slowdowns.len() < MAX_SHARED_SLOWDOWNS || slowdowns.contains_key(&destination))
        {
            slowdowns.insert(destination, now);
        }
    }
}

impl Destination {
    fn set_connection_limit(&mut self, limit: u32, ceiling: ThrottleLimits) {
        self.connection_limit = limit;
        self.share_of_connection_ceiling = f64::from(limit) / f64::from(ceiling.connections);
    }

    fn refill(&mut self, now: Duration, burst: Duration) {
        let elapsed = now.saturating_sub(self.refilled_at);
        self.refilled_at = now;
        self.available_messages += self.rate / 60.0 * elapsed.as_secs_f64();
        self.trim_to_burst(burst);
    }

    fn trim_to_burst(&mut self, burst: Duration) {
        self.available_messages = self.available_messages.min(burst_capacity(self.rate, burst));
    }

    fn time_until_next_message(&self) -> Duration {
        const SHORTEST: Duration = Duration::from_millis(1);
        Duration::from_secs_f64((1.0 - self.available_messages) * 60.0 / self.rate).max(SHORTEST)
    }
}

fn burst_capacity(rate: f64, burst: Duration) -> f64 {
    (rate * burst.as_secs_f64() / 60.0).max(1.0)
}
