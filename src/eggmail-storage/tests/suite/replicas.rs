use std::time::Duration;

use eggmail_storage::records::{PeerSignal, PeerSignalKind, ReceivedPeerSignal};
use eggmail_storage::stores::replicas::ReplicaCoordination;

use crate::harness::{HOUR, TestStore, only, together};

fn replicas(store: &TestStore) -> &ReplicaCoordination {
    store.coordination.as_ref().expect("PostgreSQL coordinates replicas")
}

async fn beat(store: &TestStore, replica: &str, live_for: Duration) -> Vec<String> {
    replicas(store).beat(replica, live_for).await.expect("the heartbeat is answered")
}

async fn publish(store: &TestStore, replica: &str, signals: &[PeerSignal]) {
    replicas(store).publish_signals(replica, signals).await.expect("the signals are published");
}

async fn signals(store: &TestStore, replica: &str) -> Vec<ReceivedPeerSignal> {
    replicas(store).signals_of_others(replica).await.expect("the signals are readable")
}

fn opened(key: &str, seconds: u64) -> PeerSignal {
    let duration = Duration::from_secs(seconds);
    PeerSignal { kind: PeerSignalKind::CircuitOpened, key: key.to_owned(), valid_for: duration, cooldown: duration }
}

fn slowed(key: &str, valid_for: Duration) -> PeerSignal {
    PeerSignal {
        kind: PeerSignalKind::DestinationSlowedDown,
        key: key.to_owned(),
        valid_for,
        cooldown: Duration::ZERO,
    }
}

fn digests(keys: &[&str]) -> Vec<String> {
    keys.iter().map(|key| (*key).to_owned()).collect()
}

async fn add_failures(store: &TestStore, keys: &[&str], bucket: i64, first_kept_bucket: i64) {
    let added = replicas(store).add_auth_failures(&digests(keys), bucket, first_kept_bucket).await;
    added.expect("the failures are counted");
}

async fn clear_failures(store: &TestStore, keys: &[&str]) {
    replicas(store).clear_auth_failures(&digests(keys)).await.expect("the failures are cleared");
}

async fn failures(store: &TestStore, keys: &[&str], first_bucket: i64) -> Vec<(String, i64, i64)> {
    let counts = replicas(store).auth_failures(&digests(keys), first_bucket).await.expect("the counts are readable");
    counts.into_iter().map(|count| (count.key_digest, count.bucket, count.count)).collect()
}

on_postgres_store! {
    async fn heartbeats_list_the_live_replicas(store) {
        for (replica, live) in [("b", vec!["b"]), ("a", vec!["a", "b"]), ("c", vec!["a", "b", "c"])] {
            assert_eq!(beat(&store, replica, HOUR).await, live);
        }
    }

    async fn a_silent_replica_drops_out(store) {
        beat(&store, "a", HOUR).await;
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(beat(&store, "b", Duration::from_secs(2)).await, ["b"]);
        assert_eq!(beat(&store, "b", HOUR).await, ["a", "b"]);
    }

    async fn a_replica_that_leaves_takes_its_signals_with_it(store) {
        beat(&store, "a", HOUR).await;
        beat(&store, "b", HOUR).await;
        publish(&store, "b", &[opened("mx:mail.example", 300)]).await;
        assert_eq!(signals(&store, "a").await.len(), 1);
        replicas(&store).leave("b").await.expect("the replica leaves");
        assert_eq!(beat(&store, "a", HOUR).await, ["a"]);
        assert!(signals(&store, "a").await.is_empty());
    }

    async fn signals_reach_the_other_replicas_while_they_are_valid(store) {
        publish(
            &store,
            "a",
            &[
                opened("mx:mail.example", 300),
                slowed("big.example", HOUR),
                slowed("short.example", Duration::from_millis(100)),
            ],
        )
        .await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(signals(&store, "a").await.is_empty());
        let mut seen = signals(&store, "b").await;
        seen.sort_by_key(|received| received.signal.kind);
        assert!(seen.iter().all(|received| received.replica_name == "a"));
        let keys: Vec<&str> = seen.iter().map(|received| received.signal.key.as_str()).collect();
        assert_eq!(keys, ["mx:mail.example", "big.example"]);
        assert!((Duration::from_secs(280)..Duration::from_secs(300)).contains(&seen[0].signal.valid_for));
        assert_eq!(seen[0].signal.cooldown, Duration::from_secs(300));
        assert_eq!(seen[1].signal.cooldown, Duration::ZERO);
    }

    async fn a_newer_signal_replaces_the_older_one_of_the_same_replica(store) {
        publish(&store, "a", &[opened("mx:mail.example", 300)]).await;
        let first = only(signals(&store, "c").await);
        tokio::time::sleep(Duration::from_millis(20)).await;
        publish(&store, "a", &[opened("mx:mail.example", 900)]).await;
        let second = only(signals(&store, "c").await);
        assert!(second.raised_at > first.raised_at);
        assert_eq!(second.signal.cooldown, Duration::from_secs(900));
        assert!(second.signal.valid_for > Duration::from_secs(600));
        publish(&store, "b", &[opened("mx:mail.example", 120)]).await;
        let senders: Vec<String> =
            signals(&store, "c").await.into_iter().map(|received| received.replica_name).collect();
        assert_eq!(senders, ["a", "b"]);
    }

    async fn failed_logins_add_up_and_old_buckets_are_pruned(store) {
        add_failures(&store, &["ip-1", "user-1"], 100, 90).await;
        add_failures(&store, &["ip-1"], 100, 90).await;
        add_failures(&store, &["ip-1", "ip-1"], 101, 90).await;
        add_failures(&store, &["ip-2"], 95, 90).await;
        let row = |key: &str, bucket, count| (key.to_owned(), bucket, count);
        let expected = [row("ip-1", 100, 2), row("ip-1", 101, 1), row("user-1", 100, 1)];
        assert_eq!(failures(&store, &["ip-1", "user-1"], 0).await, expected);
        assert_eq!(failures(&store, &["ip-1"], 101).await, [row("ip-1", 101, 1)]);
        assert!(failures(&store, &[], 0).await.is_empty());
        add_failures(&store, &["ip-3"], 120, 98).await;
        assert!(failures(&store, &["ip-2"], 0).await.is_empty());
        assert_eq!(failures(&store, &["ip-1", "user-1"], 0).await, expected);
    }

    async fn a_cleared_key_starts_again(store) {
        add_failures(&store, &["user-1", "user-2"], 100, 90).await;
        add_failures(&store, &["user-1"], 101, 90).await;
        clear_failures(&store, &["user-1"]).await;
        clear_failures(&store, &[]).await;
        assert!(failures(&store, &["user-1"], 0).await.is_empty());
        assert_eq!(failures(&store, &["user-2"], 0).await.len(), 1);
    }

    async fn concurrent_failures_and_clears_never_block_each_other(store) {
        let parity = |number: i64| if number % 2 == 0 { "even" } else { "odd" };
        together((0..40).map(|number| {
            let store = &store;
            async move { add_failures(store, &["shared", parity(number)], 100, 90).await }
        }))
        .await;
        let counts = failures(&store, &["shared", "even", "odd"], 0).await;
        let counts: Vec<(&str, i64)> = counts.iter().map(|(key, _, count)| (key.as_str(), *count)).collect();
        assert_eq!(counts, [("even", 20), ("odd", 20), ("shared", 40)]);
        together((0..40).map(|number| {
            let store = &store;
            async move {
                let keys = if number % 2 == 0 { ["even", "odd"] } else { ["odd", "even"] };
                clear_failures(store, &keys).await;
                add_failures(store, &["shared"], 100 + number, 95).await;
            }
        }))
        .await;
        assert!(failures(&store, &["even", "odd"], 0).await.is_empty());
    }
}

on_every_store! {
    async fn only_postgres_coordinates_replicas(store) {
        assert_eq!(store.coordination.is_some(), store.is_postgres());
    }
}
