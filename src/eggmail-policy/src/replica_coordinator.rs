use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{BoxFuture, Clock, LogLevel, MtaLog};
use eggmail_storage::records::{PeerSignal, PeerSignalKind, ReceivedPeerSignal};
use eggmail_storage::stores::replicas::ReplicaCoordination;
use eggmail_storage::{Result as StorageResult, StorageError};
use time::OffsetDateTime;
use tokio::sync::Mutex;
use tokio::time::{MissedTickBehavior, interval, timeout};

use crate::destination_throttle::{DestinationThrottle, ReplicaShare};
use crate::invalid_option::InvalidOption;
use crate::route_health::RouteHealth;

const LOG_SOURCE: &str = "replicas";
const MAX_REMEMBERED_SLOWDOWNS: usize = 10_000;

pub trait ReplicaExchange: Send + Sync {
    fn beat<'a>(&'a self, replica_name: &'a str, live_for: Duration) -> BoxFuture<'a, StorageResult<Vec<String>>>;

    fn leave<'a>(&'a self, replica_name: &'a str) -> BoxFuture<'a, StorageResult<()>>;

    fn publish_signals<'a>(
        &'a self,
        replica_name: &'a str,
        signals: &'a [PeerSignal],
    ) -> BoxFuture<'a, StorageResult<()>>;

    fn signals_of_others<'a>(
        &'a self,
        replica_name: &'a str,
    ) -> BoxFuture<'a, StorageResult<Vec<ReceivedPeerSignal>>>;
}

impl ReplicaExchange for ReplicaCoordination {
    fn beat<'a>(&'a self, replica_name: &'a str, live_for: Duration) -> BoxFuture<'a, StorageResult<Vec<String>>> {
        Box::pin(self.beat(replica_name, live_for))
    }

    fn leave<'a>(&'a self, replica_name: &'a str) -> BoxFuture<'a, StorageResult<()>> {
        Box::pin(self.leave(replica_name))
    }

    fn publish_signals<'a>(
        &'a self,
        replica_name: &'a str,
        signals: &'a [PeerSignal],
    ) -> BoxFuture<'a, StorageResult<()>> {
        Box::pin(self.publish_signals(replica_name, signals))
    }

    fn signals_of_others<'a>(
        &'a self,
        replica_name: &'a str,
    ) -> BoxFuture<'a, StorageResult<Vec<ReceivedPeerSignal>>> {
        Box::pin(self.signals_of_others(replica_name))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplicaCoordinatorOptions {
    pub interval: Duration,
    pub live_for: Duration,
    pub slowdown_valid_for: Duration,
    pub round_timeout: Duration,
}

impl Default for ReplicaCoordinatorOptions {
    fn default() -> Self {
        Self {
            interval: Duration::from_secs(5),
            live_for: Duration::from_secs(20),
            slowdown_valid_for: Duration::from_secs(2 * 60),
            round_timeout: Duration::from_secs(4),
        }
    }
}

#[derive(Debug)]
pub enum CoordinationError {
    Storage(StorageError),
    TimedOut(Duration),
}

impl fmt::Display for CoordinationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Storage(error) => error.fmt(formatter),
            Self::TimedOut(limit) => write!(formatter, "the replica coordination did not finish within {limit:?}"),
        }
    }
}

impl Error for CoordinationError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Storage(error) => error.source(),
            Self::TimedOut(_) => None,
        }
    }
}

impl From<StorageError> for CoordinationError {
    fn from(error: StorageError) -> Self {
        Self::Storage(error)
    }
}

pub struct ReplicaCoordinator {
    exchange: Arc<dyn ReplicaExchange>,
    replica_name: String,
    clock: Arc<dyn Clock>,
    throttle: Arc<DestinationThrottle>,
    health: Arc<RouteHealth>,
    options: ReplicaCoordinatorOptions,
    log: Arc<dyn MtaLog>,
    rounds: Mutex<Rounds>,
}

#[derive(Default)]
struct Rounds {
    unsent_slowdowns: HashMap<String, Duration>,
    unsent_opened_hosts: HashMap<String, (Duration, Duration)>,
    applied_slowdowns: HashMap<(String, String), OffsetDateTime>,
}

impl ReplicaCoordinator {
    pub fn new(
        exchange: Arc<dyn ReplicaExchange>,
        replica_name: impl Into<String>,
        clock: Arc<dyn Clock>,
        throttle: Arc<DestinationThrottle>,
        health: Arc<RouteHealth>,
        options: ReplicaCoordinatorOptions,
        log: Arc<dyn MtaLog>,
    ) -> Result<Self, InvalidOption> {
        let replica_name = replica_name.into();
        InvalidOption::unless(!replica_name.trim().is_empty(), "a replica needs a name")?;
        InvalidOption::unless(
            !options.interval.is_zero()
                && options.live_for > options.interval
                && !options.slowdown_valid_for.is_zero()
                && !options.round_timeout.is_zero(),
            "replicas must stay live for longer than the interval between their beats",
        )?;
        throttle.share_slowdowns();
        health.share_opened_hosts();
        Ok(Self { exchange, replica_name, clock, throttle, health, options, log, rounds: Mutex::default() })
    }

    pub async fn run(&self) {
        let mut ticks = interval(self.options.interval);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.run_once().await {
                self.warn("could not coordinate with the other replicas; keeping the last share", &error);
            }
        }
    }

    pub async fn run_once(&self) -> Result<(), CoordinationError> {
        let limit = self.options.round_timeout;
        let mut rounds = self.rounds.lock().await;
        timeout(limit, self.coordinate(&mut rounds)).await.map_err(|_| CoordinationError::TimedOut(limit))??;
        Ok(())
    }

    pub async fn leave(&self) {
        if let Err(error) = self.exchange.leave(&self.replica_name).await {
            self.warn("could not leave the replica set cleanly; the others will notice soon", &error);
        }
    }

    async fn coordinate(&self, rounds: &mut Rounds) -> StorageResult<()> {
        let live = self.exchange.beat(&self.replica_name, self.options.live_for).await?;
        self.throttle.set_share(share_of(&self.replica_name, &live));
        let now = self.clock.monotonic();
        rounds.unsent_slowdowns.extend(
            self.throttle
                .take_slowdowns()
                .into_iter()
                .map(|slowdown| (slowdown.destination, slowdown.happened_at + self.options.slowdown_valid_for)),
        );
        rounds.unsent_opened_hosts.extend(
            self.health.take_opened_hosts().into_iter().map(|opened| (opened.host, (opened.retry_at, opened.cooldown))),
        );
        let signals = rounds.current_signals(now);
        if !signals.is_empty() {
            self.exchange.publish_signals(&self.replica_name, &signals).await?;
            rounds.unsent_slowdowns.clear();
            rounds.unsent_opened_hosts.clear();
        }

        for received in self.exchange.signals_of_others(&self.replica_name).await? {
            self.apply(rounds, received);
        }
        Ok(())
    }

    fn apply(&self, rounds: &mut Rounds, received: ReceivedPeerSignal) {
        let ReceivedPeerSignal { replica_name, signal, raised_at } = received;
        match signal.kind {
            PeerSignalKind::CircuitOpened => {
                self.health.adopt_opened_host(&signal.key, signal.valid_for, signal.cooldown);
            }
            PeerSignalKind::DestinationSlowedDown => {
                let publication = (replica_name, signal.key);
                if rounds.applied_slowdowns.get(&publication).is_some_and(|applied| *applied >= raised_at) {
                    return;
                }

                self.throttle.slow_down_for_peer(&publication.1);
                rounds.applied_slowdowns.insert(publication, raised_at);
                rounds.forget_old_publications(self.options.slowdown_valid_for);
            }
        }
    }

    fn warn(&self, message: &str, error: &(dyn Error + 'static)) {
        self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(error));
    }
}

impl Rounds {
    fn current_signals(&mut self, now: Duration) -> Vec<PeerSignal> {
        self.unsent_slowdowns.retain(|_, ends_at| *ends_at > now);
        self.unsent_opened_hosts.retain(|_, (retry_at, _)| *retry_at > now);
        let slowdowns = self.unsent_slowdowns.iter().map(|(destination, ends_at)| PeerSignal {
            kind: PeerSignalKind::DestinationSlowedDown,
            key: destination.clone(),
            valid_for: ends_at.saturating_sub(now),
            cooldown: Duration::ZERO,
        });
        let opened_hosts = self.unsent_opened_hosts.iter().map(|(host, (retry_at, cooldown))| PeerSignal {
            kind: PeerSignalKind::CircuitOpened,
            key: host.clone(),
            valid_for: retry_at.saturating_sub(now),
            cooldown: *cooldown,
        });
        slowdowns.chain(opened_hosts).collect()
    }

    fn forget_old_publications(&mut self, valid_for: Duration) {
        if self.applied_slowdowns.len() <= MAX_REMEMBERED_SLOWDOWNS {
            return;
        }

        if let Some(newest) = self.applied_slowdowns.values().max().copied() {
            self.applied_slowdowns.retain(|_, raised_at| newest - *raised_at <= valid_for);
        }
    }
}

fn share_of(replica_name: &str, live: &[String]) -> ReplicaShare {
    let position = live.iter().position(|name| name == replica_name);
    let index = position.unwrap_or(live.len());
    let count = live.len() + usize::from(position.is_none());
    let count = u32::try_from(count).unwrap_or(u32::MAX);
    ReplicaShare { index: u32::try_from(index).unwrap_or(u32::MAX - 1), count }
}
