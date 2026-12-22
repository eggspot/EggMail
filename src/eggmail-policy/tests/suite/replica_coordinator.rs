use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::{BoxFuture, Clock as _, NullLog};
use eggmail_policy::destination_throttle::{ReplicaShare, ThrottleSnapshot};
use eggmail_policy::replica_coordinator::CoordinationError;
use eggmail_policy::route_health::CircuitState;
use eggmail_policy::{
    Admission, DestinationThrottle, HealthKey, ReplicaCoordinator, ReplicaCoordinatorOptions, ReplicaExchange,
    RouteHealth, RouteHealthOptions, ThrottleLease, ThrottleLimits, ThrottleOptions, ThrottleSignal,
};
use eggmail_storage::records::{PeerSignal, PeerSignalKind, ReceivedPeerSignal};
use eggmail_storage::{Result, StorageError};
use eggmail_testkit::ManualClock;
use time::OffsetDateTime;

use crate::support::{MINUTE, SECOND, clock};

const GMAIL: &str = "gmail.com";
const DOWN: &str = "mx.down.example";

struct Database {
    clock: Arc<ManualClock>,
    beats: Mutex<HashMap<String, (OffsetDateTime, Duration)>>,
    signals: Mutex<Vec<PublishedSignal>>,
}

#[derive(Clone)]
struct PublishedSignal {
    replica_name: String,
    signal: PeerSignal,
    raised_at: OffsetDateTime,
}

impl Database {
    fn new(clock: &Arc<ManualClock>) -> Arc<Self> {
        Arc::new(Self { clock: clock.clone(), beats: Mutex::default(), signals: Mutex::default() })
    }

    fn signals_except_of(&self, replica_name: &str) -> Vec<ReceivedPeerSignal> {
        let now = self.clock.now();
        let published = lock(&self.signals).clone();
        published
            .into_iter()
            .filter(|published| published.replica_name != replica_name)
            .filter_map(|PublishedSignal { replica_name, signal, raised_at }| {
                let valid_for = Duration::try_from(raised_at + signal.valid_for - now).ok()?;
                let signal = PeerSignal { valid_for, ..signal };
                (!valid_for.is_zero()).then_some(ReceivedPeerSignal { replica_name, signal, raised_at })
            })
            .collect()
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl ReplicaExchange for Database {
    fn beat<'a>(&'a self, replica_name: &'a str, live_for: Duration) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(async move {
            let now = self.clock.now();
            let mut beats = lock(&self.beats);
            beats.insert(replica_name.to_owned(), (now, live_for));
            beats.retain(|_, (at, live_for)| now - *at < *live_for);
            let mut live: Vec<String> = beats.keys().cloned().collect();
            live.sort();
            Ok(live)
        })
    }

    fn leave<'a>(&'a self, replica_name: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            lock(&self.beats).remove(replica_name);
            lock(&self.signals).retain(|published| published.replica_name != replica_name);
            Ok(())
        })
    }

    fn publish_signals<'a>(&'a self, replica_name: &'a str, signals: &'a [PeerSignal]) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let raised_at = self.clock.now();
            let mut published = lock(&self.signals);
            for signal in signals {
                published.retain(|earlier| {
                    let is_same = earlier.signal.kind == signal.kind && earlier.signal.key == signal.key;
                    earlier.replica_name != replica_name || !is_same
                });
                let replica_name = replica_name.to_owned();
                published.push(PublishedSignal { replica_name, signal: signal.clone(), raised_at });
            }
            Ok(())
        })
    }

    fn signals_of_others<'a>(&'a self, replica_name: &'a str) -> BoxFuture<'a, Result<Vec<ReceivedPeerSignal>>> {
        Box::pin(async move { Ok(self.signals_except_of(replica_name)) })
    }
}

struct FlakyDatabase {
    database: Arc<Database>,
    refuses_signals: AtomicBool,
    hangs: AtomicBool,
}

impl FlakyDatabase {
    fn over(database: &Arc<Database>) -> Arc<Self> {
        let database = Arc::clone(database);
        Arc::new(Self { database, refuses_signals: AtomicBool::new(false), hangs: AtomicBool::new(false) })
    }
}

impl ReplicaExchange for FlakyDatabase {
    fn beat<'a>(&'a self, replica_name: &'a str, live_for: Duration) -> BoxFuture<'a, Result<Vec<String>>> {
        Box::pin(async move {
            if self.hangs.load(Ordering::SeqCst) {
                std::future::pending::<()>().await;
            }
            self.database.beat(replica_name, live_for).await
        })
    }

    fn leave<'a>(&'a self, replica_name: &'a str) -> BoxFuture<'a, Result<()>> {
        self.database.leave(replica_name)
    }

    fn publish_signals<'a>(&'a self, replica_name: &'a str, signals: &'a [PeerSignal]) -> BoxFuture<'a, Result<()>> {
        if self.refuses_signals.load(Ordering::SeqCst) {
            return Box::pin(async { Err(StorageError::unavailable("the database is unavailable")) });
        }
        self.database.publish_signals(replica_name, signals)
    }

    fn signals_of_others<'a>(&'a self, replica_name: &'a str) -> BoxFuture<'a, Result<Vec<ReceivedPeerSignal>>> {
        self.database.signals_of_others(replica_name)
    }
}

struct Replica {
    throttle: Arc<DestinationThrottle>,
    health: Arc<RouteHealth>,
    coordinator: ReplicaCoordinator,
}

impl Replica {
    fn start(name: &str, clock: &Arc<ManualClock>, exchange: Arc<dyn ReplicaExchange>) -> Self {
        Self::with(name, clock, exchange, 20, ReplicaCoordinatorOptions::default())
    }

    fn with(
        name: &str,
        clock: &Arc<ManualClock>,
        exchange: Arc<dyn ReplicaExchange>,
        connections: u32,
        options: ReplicaCoordinatorOptions,
    ) -> Self {
        let ceiling = ThrottleLimits { connections, messages_per_minute: 600.0 };
        let throttle_options = ThrottleOptions { ceiling, initial: ceiling, ..ThrottleOptions::default() };
        let throttle = DestinationThrottle::new(clock.clone(), throttle_options).expect("valid options");
        let health = RouteHealth::new(clock.clone(), RouteHealthOptions::default()).expect("valid options");
        let coordinator = ReplicaCoordinator::new(
            exchange,
            name,
            clock.clone(),
            Arc::clone(&throttle),
            Arc::clone(&health),
            options,
            Arc::new(NullLog),
        );
        Self { throttle, health, coordinator: coordinator.expect("valid options") }
    }

    async fn round(&self) {
        self.coordinator.run_once().await.expect("the round works");
    }

    fn share(&self) -> (u32, u32) {
        let ReplicaShare { index, count } = self.throttle.share();
        (index, count)
    }

    fn use_destination(&self, destination: &str) {
        drop(self.throttle.acquire(destination).ok().expect("allowed"));
    }

    fn limits(&self, destination: &str) -> ThrottleSnapshot {
        self.throttle.snapshot(destination).expect("tracked")
    }

    fn fail(&self, key: &HealthKey) {
        for _ in 0..5 {
            self.health.report_failure(key);
        }
    }
}

struct Pair {
    clock: Arc<ManualClock>,
    database: Arc<Database>,
    a: Replica,
    b: Replica,
}

impl Pair {
    async fn start() -> Self {
        let clock = clock();
        let database = Database::new(&clock);
        let a = Replica::start("a", &clock, database.clone());
        let b = Replica::start("b", &clock, database.clone());
        let pair = Self { clock, database, a, b };
        pair.round().await;
        pair.a.round().await;
        pair
    }

    async fn round(&self) {
        self.a.round().await;
        self.b.round().await;
    }
}

fn down() -> HealthKey {
    HealthKey::mx_host(DOWN)
}

#[tokio::test]
async fn a_single_replica_keeps_the_full_ceilings() {
    let clock = clock();
    let replica = Replica::start("a", &clock, Database::new(&clock));
    replica.round().await;
    assert_eq!(replica.share(), (0, 1));
    replica.use_destination(GMAIL);
    assert_eq!(replica.limits(GMAIL).ceiling, ThrottleLimits { connections: 20, messages_per_minute: 600.0 });
}

#[tokio::test]
async fn replicas_together_stay_within_the_ceilings() {
    let clock = clock();
    let database = Database::new(&clock);
    let replicas = ["a", "b", "c"].map(|name| Replica::start(name, &clock, database.clone()));
    for replica in replicas.iter().chain(&replicas) {
        replica.round().await;
    }
    assert_eq!(replicas.each_ref().map(Replica::share), [(0, 3), (1, 3), (2, 3)]);
    let leases: Vec<ThrottleLease> = replicas
        .iter()
        .flat_map(|replica| std::iter::from_fn(|| replica.throttle.acquire(GMAIL).ok()))
        .collect();
    assert_eq!(leases.len(), 20);
    let ceilings = replicas.each_ref().map(|replica| replica.limits(GMAIL).ceiling);
    assert_eq!(ceilings.map(|ceiling| ceiling.connections), [7, 7, 6]);
    assert_eq!(ceilings.map(|ceiling| ceiling.messages_per_minute), [200.0; 3]);
}

#[tokio::test]
async fn a_destination_in_use_is_rescaled_when_a_replica_joins_and_leaves() {
    let clock = clock();
    let database = Database::new(&clock);
    let a = Replica::start("a", &clock, database.clone());
    a.round().await;
    a.use_destination(GMAIL);
    let whole = ThrottleLimits { connections: 20, messages_per_minute: 600.0 };
    let half = ThrottleLimits { connections: 10, messages_per_minute: 300.0 };
    assert_eq!((a.limits(GMAIL).limits, a.limits(GMAIL).ceiling), (whole, whole));

    let b = Replica::start("b", &clock, database);
    b.round().await;
    a.round().await;
    assert_eq!((a.limits(GMAIL).limits, a.limits(GMAIL).ceiling), (half, half));
    b.coordinator.leave().await;
    a.round().await;
    assert_eq!((a.limits(GMAIL).limits, a.limits(GMAIL).ceiling), (whole, whole));
}

#[tokio::test]
async fn a_silent_replica_loses_its_share_after_a_while() {
    let pair = Pair::start().await;
    pair.a.use_destination(GMAIL);
    pair.clock.advance(19 * SECOND);
    pair.a.round().await;
    assert_eq!((pair.a.share(), pair.a.limits(GMAIL).ceiling.connections), ((0, 2), 10));
    pair.clock.advance(2 * SECOND);
    pair.a.round().await;
    assert_eq!((pair.a.share(), pair.a.limits(GMAIL).ceiling.connections), ((0, 1), 20));
}

#[tokio::test]
async fn replicas_that_come_and_go_never_raise_a_lowered_limit() {
    let clock = clock();
    let database = Database::new(&clock);
    let [a, b, c] = ["a", "b", "c"].map(|name| {
        Replica::with(name, &clock, database.clone(), 7, ReplicaCoordinatorOptions::default())
    });
    a.round().await;
    a.throttle.report(GMAIL, ThrottleSignal::Throttled);
    assert_eq!(a.limits(GMAIL).limits.connections, 3);
    for _ in 0..5 {
        b.round().await;
        c.round().await;
        a.round().await;
        b.coordinator.leave().await;
        c.coordinator.leave().await;
        a.round().await;
    }
    assert_eq!(a.limits(GMAIL).limits.connections, 3);
}

#[tokio::test]
async fn a_destination_that_slows_one_replica_down_slows_the_others_down_once() {
    let pair = Pair::start().await;
    pair.b.use_destination(GMAIL);
    let before = pair.b.limits(GMAIL).limits.messages_per_minute;
    pair.a.throttle.report(GMAIL, ThrottleSignal::Throttled);
    pair.round().await;
    assert_eq!(pair.b.limits(GMAIL).limits.messages_per_minute, before / 2.0);

    pair.clock.advance(70 * SECOND);
    pair.round().await;
    assert_eq!(pair.b.limits(GMAIL).limits.messages_per_minute, before / 2.0);
    let of_b = pair.database.signals_except_of("a");
    assert!(of_b.is_empty(), "a slowdown learned from a peer is not passed on: {of_b:?}");
}

#[tokio::test]
async fn a_slowdown_counts_for_a_destination_not_used_yet() {
    let pair = Pair::start().await;
    pair.a.throttle.report("big.example", ThrottleSignal::Throttled);
    pair.round().await;
    assert!(pair.b.limits("big.example").is_slowed_down());
}

#[tokio::test]
async fn a_host_one_replica_found_down_is_skipped_by_the_others_until_the_same_time() {
    let pair = Pair::start().await;
    pair.a.fail(&down());
    assert_eq!(pair.b.health.admit(&down()), Admission::Allowed);
    pair.round().await;
    assert_eq!(pair.b.health.state(&down()), pair.a.health.state(&down()));
    assert!(pair.b.health.admit(&down()).is_rejected());
    pair.b.round().await;
    assert!(pair.database.signals_except_of("a").is_empty());
    pair.clock.advance(5 * MINUTE + SECOND);
    assert_eq!(pair.b.health.admit(&down()), Admission::Probe);
}

#[tokio::test]
async fn a_long_back_off_of_a_peer_is_never_adopted_in_full() {
    let pair = Pair::start().await;
    pair.a.fail(&down());
    for minutes in [5, 10, 20] {
        pair.clock.advance(minutes * MINUTE + SECOND);
        assert_eq!(pair.a.health.admit(&down()), Admission::Probe);
        pair.a.health.report_failure(&down());
    }
    pair.round().await;
    let retry_in = |replica: &Replica| match replica.health.state(&down()) {
        CircuitState::Open { retry_at } => retry_at - pair.clock.now(),
        state => panic!("the circuit is {state:?}"),
    };
    assert!(retry_in(&pair.a) > 39 * MINUTE);
    assert!(retry_in(&pair.b) <= 5 * MINUTE);
}

#[tokio::test]
async fn one_sick_replica_cannot_close_a_relay_for_the_others() {
    let pair = Pair::start().await;
    let relay = HealthKey::route("relay-1");
    pair.a.fail(&relay);
    pair.round().await;
    assert!(matches!(pair.a.health.state(&relay), CircuitState::Open { .. }));
    assert_eq!(pair.b.health.tracked_targets(), 0);
}

#[tokio::test]
async fn a_replica_trusts_its_own_recent_connection_more_than_a_peer() {
    let pair = Pair::start().await;
    pair.b.health.report_success(&down());
    pair.a.fail(&down());
    pair.round().await;
    assert_eq!(pair.b.health.state(&down()), CircuitState::Closed);
    pair.clock.advance(125 * SECOND);
    pair.round().await;
    assert!(matches!(pair.b.health.state(&down()), CircuitState::Open { .. }));
}

#[tokio::test]
async fn a_circuit_that_closed_meanwhile_is_not_adopted() {
    let pair = Pair::start().await;
    pair.a.fail(&down());
    pair.a.round().await;
    pair.clock.advance(6 * MINUTE);
    pair.b.round().await;
    assert_eq!(pair.b.health.tracked_targets(), 0);
}

#[tokio::test]
async fn a_failed_round_keeps_its_signals_and_the_last_share() {
    let clock = clock();
    let database = Database::new(&clock);
    let flaky = FlakyDatabase::over(&database);
    let a = Replica::start("a", &clock, flaky.clone());
    let b = Replica::start("b", &clock, database.clone());
    b.round().await;
    a.round().await;
    a.throttle.report(GMAIL, ThrottleSignal::Throttled);
    a.fail(&down());
    flaky.refuses_signals.store(true, Ordering::SeqCst);
    for _ in 0..20 {
        assert!(matches!(a.coordinator.run_once().await, Err(CoordinationError::Storage(_))));
    }
    assert_eq!(a.share(), (0, 2));
    flaky.refuses_signals.store(false, Ordering::SeqCst);
    a.round().await;
    assert_eq!(database.signals_except_of("b").len(), 2);
    b.round().await;
    assert!(b.limits(GMAIL).is_slowed_down());
}

#[tokio::test]
async fn a_signal_that_ended_before_it_could_be_published_is_dropped() {
    let clock = clock();
    let database = Database::new(&clock);
    let flaky = FlakyDatabase::over(&database);
    let replica = Replica::start("a", &clock, flaky.clone());
    replica.fail(&down());
    replica.throttle.report(GMAIL, ThrottleSignal::Throttled);
    flaky.refuses_signals.store(true, Ordering::SeqCst);
    assert!(replica.coordinator.run_once().await.is_err());
    clock.advance(6 * MINUTE);
    flaky.refuses_signals.store(false, Ordering::SeqCst);
    replica.round().await;
    assert!(database.signals_except_of("b").is_empty());
}

#[tokio::test]
async fn a_round_that_hangs_times_out_and_the_next_one_works() {
    let clock = clock();
    let flaky = FlakyDatabase::over(&Database::new(&clock));
    let options = ReplicaCoordinatorOptions { round_timeout: Duration::from_millis(100), ..Default::default() };
    let replica = Replica::with("a", &clock, flaky.clone(), 20, options);
    flaky.hangs.store(true, Ordering::SeqCst);
    assert!(matches!(replica.coordinator.run_once().await, Err(CoordinationError::TimedOut(_))));
    flaky.hangs.store(false, Ordering::SeqCst);
    replica.round().await;
    assert_eq!(replica.share(), (0, 1));
}

#[tokio::test]
async fn a_replica_that_leaves_takes_its_signals_with_it() {
    let clock = clock();
    let database = Database::new(&clock);
    let a = Replica::start("a", &clock, database.clone());
    let b = Replica::start("b", &clock, database);
    a.throttle.report(GMAIL, ThrottleSignal::Throttled);
    a.round().await;
    a.coordinator.leave().await;
    b.round().await;
    assert_eq!(b.share(), (0, 1));
    assert!(b.throttle.snapshot(GMAIL).is_none());
}

#[tokio::test]
async fn what_is_kept_for_peers_is_bounded() {
    let clock = clock();
    let database = Database::new(&clock);
    let replica = Replica::start("a", &clock, database.clone());
    for i in 0..6_000 {
        replica.throttle.report(&format!("d{i}.example"), ThrottleSignal::Throttled);
        replica.fail(&HealthKey::mx_host(&format!("mx{i}.example")));
    }
    replica.round().await;
    let published = database.signals_except_of("b");
    for kind in [PeerSignalKind::DestinationSlowedDown, PeerSignalKind::CircuitOpened] {
        let count = published.iter().filter(|received| received.signal.kind == kind).count();
        assert!((1..=4_096).contains(&count), "{count} signals of {kind:?}");
    }
}

#[test]
fn a_replica_needs_a_name_and_must_live_longer_than_its_interval() {
    let clock = clock();
    let start = |name: &str, options| {
        ReplicaCoordinator::new(
            Database::new(&clock),
            name,
            clock.clone(),
            DestinationThrottle::new(clock.clone(), ThrottleOptions::default()).expect("valid options"),
            RouteHealth::new(clock.clone(), RouteHealthOptions::default()).expect("valid options"),
            options,
            Arc::new(NullLog),
        )
    };
    let short_lived = ReplicaCoordinatorOptions { interval: 10 * SECOND, live_for: 10 * SECOND, ..Default::default() };
    assert!(start("a", short_lived).is_err());
    assert!(start(" ", ReplicaCoordinatorOptions::default()).is_err());
    assert!(start("a", ReplicaCoordinatorOptions::default()).is_ok());
}
