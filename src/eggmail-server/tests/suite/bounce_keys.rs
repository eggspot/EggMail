use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock as _;
use eggmail_core::secrets::{SecretProtector as _, SecretPurpose};
use eggmail_dsn::{BounceTokens, KeyRing};
use eggmail_server::secrets::bounce_keys::{
    self, BounceKeyRotation, BounceKeysRotated, PENDING_PERIOD, RELOAD_INTERVAL, RotationRefusal, check_rotation,
    retention_days,
};
use eggmail_storage::records::VerpKey;
use eggmail_testkit::{ManualClock, PlainSecrets, Random, accelerated};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::stores::{DAY, HOUR, MINUTE, TestStore, only, together};

const TENANT: Uuid = Uuid::from_u128(0xa000_0000_0000_7000_8000_0000_0000_0002);
const DOMAIN: Uuid = Uuid::from_u128(0xd000_0000_0000_7000_8000_0000_0000_0002);
const DESTINATION: &str = "example.net";
const MAX_TOKEN_AGE: Duration = Duration::from_secs(14 * 24 * 60 * 60);
const A_YEAR: Duration = Duration::from_secs(365 * 24 * 60 * 60);
const SRS_MAX_AGE_DAYS: u32 = 21;
const LEASE_NAME: &str = "verp-keys";

struct Replica {
    ring: Arc<KeyRing>,
    tokens: BounceTokens,
    rotation: Arc<BounceKeyRotation>,
}

impl Replica {
    async fn start(store: &TestStore) -> Self {
        Self::with_rotation(store, 90).await
    }

    async fn with_rotation(store: &TestStore, rotation_days: u32) -> Self {
        Self::of(store, Arc::new(load(store).await), rotation_days)
    }

    fn of(store: &TestStore, ring: Arc<KeyRing>, rotation_days: u32) -> Self {
        let rotation = BounceKeyRotation::new(
            store.config.clone(),
            Arc::new(PlainSecrets),
            Arc::clone(&ring),
            Arc::clone(&store.clock) as _,
            Arc::clone(&store.log) as _,
            rotation_days,
            SRS_MAX_AGE_DAYS,
        );
        Self { tokens: BounceTokens::new(Arc::clone(&ring)), ring, rotation: Arc::new(rotation) }
    }

    async fn pass(&self) {
        self.rotation.run_once().await.expect("the rotation runs");
    }

    async fn rotate_now(&self, revokes_old_keys: bool) -> Result<BounceKeysRotated, RotationRefusal> {
        self.rotation.rotate_now(revokes_old_keys).await
    }

    fn sign(&self, store: &TestStore) -> String {
        self.tokens.local_part(TENANT, DOMAIN, store.now(), Some(DESTINATION))
    }

    fn verifies(&self, store: &TestStore, address: &str) -> bool {
        self.verifies_for(store, address, MAX_TOKEN_AGE)
    }

    fn verifies_for(&self, store: &TestStore, address: &str, max_age: Duration) -> bool {
        self.tokens.decode(address, store.now(), max_age).is_some()
    }

    fn key_ids(&self) -> Vec<u8> {
        let mut ids = self.ring.key_ids();
        ids.sort_unstable();
        ids
    }
}

async fn load(store: &TestStore) -> KeyRing {
    bounce_keys::load_or_create(&store.config, &PlainSecrets, &*store.clock).await.expect("the bounce keys load")
}

async fn stored(store: &TestStore) -> Vec<VerpKey> {
    store.config.verp_keys().await.expect("the keys are readable")
}

async fn stored_ids(store: &TestStore) -> Vec<u8> {
    stored(store).await.iter().map(|key| key.key_id).collect()
}

fn key(key_id: u8, activates_at: OffsetDateTime, retired_at: Option<OffsetDateTime>) -> VerpKey {
    let key_protected = PlainSecrets.protect(&KeyRing::generate_key(), SecretPurpose::VerpKey);
    let key_protected = key_protected.expect("the key is protected");
    VerpKey { key_id, key_protected, created_at: activates_at, activates_at, retired_at }
}

async fn add(store: &TestStore, keys: &[VerpKey]) {
    store.config.add_verp_keys(keys).await.expect("the keys are saved");
}

fn retention() -> Duration {
    DAY * retention_days(SRS_MAX_AGE_DAYS)
}

on_both_stores! {
    async fn a_first_start_stores_one_protected_key(store) {
        let first = Replica::start(&store).await;
        assert_eq!(first.ring.active_id(), 1);
        let stored = only(stored(&store).await);
        assert_eq!((stored.key_id, stored.retired_at), (1, None));
        assert_eq!(stored.activates_at, OffsetDateTime::UNIX_EPOCH);
        let plain = PlainSecrets.unprotect(&stored.key_protected, SecretPurpose::VerpKey).expect("the key opens");
        assert_eq!(plain.len(), 32);
        assert_ne!(stored.key_protected, plain);

        let clock_behind = ManualClock::starting_at(store.now() - MINUTE);
        let behind = bounce_keys::load_or_create(&store.config, &PlainSecrets, &clock_behind).await;
        assert_eq!(behind.expect("the bounce keys load").active_id(), 1);

        let address = first.sign(&store);
        let store = store.reopen().await;
        assert!(Replica::start(&store).await.verifies(&store, &address));
    }

    async fn replicas_that_start_together_agree_on_one_key(store) {
        let replicas = together((0..6).map(|_| Replica::start(&store))).await;
        only(stored(&store).await);
        let address = replicas[0].sign(&store);
        assert!(replicas.iter().all(|replica| replica.verifies(&store, &address)));
    }

    async fn a_key_of_another_ring_stops_the_start_and_is_kept(store) {
        let foreign = VerpKey { key_protected: vec![1, 2, 3, 4], ..key(3, store.now(), None) };
        add(&store, &[foreign]).await;
        let error = bounce_keys::load_or_create(&store.config, &PlainSecrets, &*store.clock).await.err();
        let message = error.expect("the key cannot be opened").to_string();
        assert!(message.contains("bounce key 3 "), "{message}");
        assert_eq!(stored_ids(&store).await, [3]);
    }

    async fn a_key_is_replaced_after_its_period_and_verifies_until_its_addresses_expire(store) {
        let replica = Replica::start(&store).await;
        store.clock.advance(90 * DAY - MINUTE);
        replica.pass().await;
        assert_eq!(stored_ids(&store).await, [1]);

        store.clock.advance(MINUTE);
        replica.pass().await;
        assert_eq!(stored_ids(&store).await, [1, 2]);
        assert_eq!(stored(&store).await[1].activates_at, store.now() + PENDING_PERIOD);
        assert_eq!((replica.ring.active_id(), replica.key_ids()), (1, vec![1, 2]));
        let of_first_key = replica.sign(&store);
        replica.pass().await;
        assert_eq!(stored_ids(&store).await, [1, 2]);

        store.clock.advance(PENDING_PERIOD);
        replica.pass().await;
        assert_eq!(replica.ring.active_id(), 2);
        assert_eq!(stored(&store).await[0].retired_at, None);
        let of_second_key = replica.sign(&store);
        assert!(replica.verifies(&store, &of_first_key));

        store.clock.advance(PENDING_PERIOD);
        replica.pass().await;
        assert_eq!(stored(&store).await[0].retired_at, Some(store.now()));
        assert!(replica.verifies(&store, &of_first_key));

        let store = store.reopen().await;
        let restarted = Replica::start(&store).await;
        assert_eq!(restarted.ring.active_id(), 2);
        assert!(restarted.verifies(&store, &of_first_key));

        store.clock.advance(retention() - MINUTE);
        restarted.pass().await;
        assert_eq!(stored_ids(&store).await, [1, 2]);
        store.clock.advance(MINUTE);
        restarted.pass().await;
        assert_eq!((stored_ids(&store).await, restarted.key_ids()), (vec![2], vec![2]));
        assert!(!restarted.verifies_for(&store, &of_first_key, A_YEAR));
        assert!(restarted.verifies_for(&store, &of_second_key, A_YEAR));

        store.clock.advance(90 * DAY - retention() - PENDING_PERIOD);
        restarted.pass().await;
        assert_eq!(stored_ids(&store).await, [2, 3]);
    }

    async fn replicas_that_rotate_together_add_one_key(store) {
        let replicas = together((0..3).map(|_| Replica::start(&store))).await;
        store.clock.advance(91 * DAY);
        for _ in 0..2 {
            together(replicas.iter().map(Replica::pass)).await;
        }

        assert_eq!(stored_ids(&store).await, [1, 2]);
        store.clock.advance(PENDING_PERIOD);
        together(replicas.iter().map(Replica::pass)).await;
        assert!(replicas.iter().all(|replica| replica.ring.active_id() == 2));
        let address = replicas[0].sign(&store);
        assert_eq!(address, replicas[2].sign(&store));
        assert!(replicas[1].verifies(&store, &address));

        store.clock.advance(PENDING_PERIOD);
        together(replicas.iter().map(Replica::pass)).await;
        assert!(stored(&store).await[0].retired_at.is_some());
        let clock_behind = ManualClock::starting_at(store.now() - PENDING_PERIOD + Duration::from_secs(1));
        let late = bounce_keys::load_or_create(&store.config, &PlainSecrets, &clock_behind).await;
        assert_eq!(late.expect("a key still signs").active_id(), 2);
    }

    async fn without_rotation_changes_made_by_hand_are_followed_and_old_keys_deleted(store) {
        let replica = Replica::with_rotation(&store, 0).await;
        store.clock.advance(400 * DAY);
        replica.pass().await;
        assert_eq!(stored_ids(&store).await, [1]);

        add(&store, &[key(7, store.now(), None)]).await;
        assert!(store.config.retire_verp_key(1, store.now()).await.expect("the key is retired"));
        replica.pass().await;
        assert_eq!(replica.ring.active_id(), 7);
        assert!(Replica::start(&store).await.verifies(&store, &replica.sign(&store)));
        store.clock.advance(retention());
        replica.pass().await;
        assert_eq!((stored_ids(&store).await, replica.key_ids()), (vec![7], vec![7]));
    }

    async fn key_ids_start_again_after_15_and_skip_those_in_use(store) {
        let long_ago = store.now() - 100 * DAY;
        let retired = Some(store.now());
        let epoch = OffsetDateTime::UNIX_EPOCH;
        add(&store, &[key(0, epoch, retired), key(3, epoch, retired), key(15, long_ago, None)]).await;
        let replica = Replica::start(&store).await;
        assert_eq!(replica.ring.active_id(), 15);
        replica.pass().await;
        assert_eq!(stored_ids(&store).await, [0, 1, 3, 15]);
    }

    async fn a_key_that_cannot_be_opened_leaves_the_ring_as_it_was(store) {
        let replica = Replica::start(&store).await;
        let before = replica.sign(&store);
        add(&store, &[VerpKey { key_protected: vec![1, 2, 3], ..key(4, store.now(), None) }]).await;
        let error = replica.rotation.run_once().await.expect_err("the key cannot be opened");
        assert!(error.to_string().contains("bounce key 4 "), "{error}");
        assert_eq!((replica.ring.active_id(), replica.key_ids()), (1, vec![1]));
        assert_eq!(replica.sign(&store), before);
    }

    async fn the_service_makes_its_first_pass_at_once(store) {
        let replica = Replica::start(&store).await;
        store.clock.advance(91 * DAY);
        let rotated = async {
            while replica.ring.key_ids().len() < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        };
        tokio::select! {
            () = replica.rotation.run() => panic!("the service runs until it is stopped"),
            () = rotated => {}
        }

        assert_eq!(stored_ids(&store).await, [1, 2]);
    }

    async fn rotating_at_once_with_revoking_stops_every_old_key(store) {
        let (replica, other) = (Replica::start(&store).await, Replica::start(&store).await);
        store.clock.advance(90 * DAY);
        replica.pass().await;
        let of_first_key = replica.sign(&store);
        store.clock.advance(5 * MINUTE);

        let mut result = replica.rotate_now(true).await.expect("the keys are rotated");
        result.deleted.sort_unstable();
        let expected = BounceKeysRotated {
            key_id: 3,
            signs_from: store.now(),
            retired: Vec::new(),
            deleted: vec![1, 2],
            other_replicas_by: store.now() + RELOAD_INTERVAL,
        };
        assert_eq!(result, expected);
        let only_key = only(stored(&store).await);
        assert_eq!((only_key.key_id, only_key.activates_at, only_key.retired_at), (3, store.now(), None));
        assert_eq!((replica.ring.active_id(), replica.key_ids()), (3, vec![3]));
        assert!(!replica.verifies(&store, &of_first_key));
        let of_new_key = replica.sign(&store);
        assert!(replica.verifies(&store, &of_new_key));

        assert!(!other.verifies(&store, &of_new_key));
        other.pass().await;
        assert!(other.verifies(&store, &of_new_key));
        assert!(!other.verifies(&store, &of_first_key));

        store.clock.advance(89 * DAY);
        replica.pass().await;
        assert_eq!(stored_ids(&store).await, [3]);
    }

    async fn rotating_at_once_without_revoking_keeps_what_was_signed(store) {
        let replica = Replica::start(&store).await;
        store.clock.advance(90 * DAY);
        replica.pass().await;
        let of_first_key = replica.sign(&store);

        let result = replica.rotate_now(false).await.expect("the keys are rotated");
        assert_eq!((result.key_id, result.retired, result.deleted), (3, vec![1], vec![2]));
        assert_eq!(stored_ids(&store).await, [1, 3]);
        assert_eq!(stored(&store).await[0].retired_at, Some(store.now()));
        assert_eq!(replica.ring.active_id(), 3);
        assert!(replica.verifies(&store, &of_first_key));

        store.clock.advance(PENDING_PERIOD + MINUTE);
        replica.pass().await;
        assert_eq!(replica.ring.active_id(), 3);
        store.clock.advance(retention());
        replica.pass().await;
        assert_eq!(stored_ids(&store).await, [3]);
    }

    async fn rotating_at_once_needs_an_id_that_no_kept_key_holds(store) {
        let long_ago = store.now() - 100 * DAY;
        let mut keys: Vec<_> =
            (0..15).map(|id| key(id, OffsetDateTime::UNIX_EPOCH, Some(store.now()))).collect();
        keys.push(key(15, long_ago, None));
        add(&store, &keys).await;
        let replica = Replica::start(&store).await;
        assert!(matches!(replica.rotate_now(false).await, Err(RotationRefusal::NoFreeKeyId)));
        assert_eq!((stored_ids(&store).await.len(), replica.ring.active_id()), (16, 15));

        let revoked = replica.rotate_now(true).await.expect("the keys are rotated");
        assert_eq!((revoked.key_id, revoked.deleted.len()), (0, 16));
        assert_eq!((stored_ids(&store).await, replica.ring.active_id()), (vec![0], 0));

        assert_eq!(replica.rotate_now(false).await.expect("the keys are rotated").key_id, 1);
        let mut revoked = replica.rotate_now(true).await.expect("the keys are rotated");
        revoked.deleted.sort_unstable();
        assert_eq!((revoked.key_id, revoked.deleted), (2, vec![0, 1]));
        assert_eq!(stored_ids(&store).await, [2]);
    }

    async fn rotating_at_once_gives_up_while_another_replica_changes_the_keys(store) {
        let replica = Replica::start(&store).await;
        let lease = store.config.acquire_lease(LEASE_NAME, "another-replica", 5 * MINUTE, store.now()).await;
        assert!(lease.expect("the lease is taken").is_some());
        assert!(matches!(replica.rotate_now(true).await, Err(RotationRefusal::Busy)));
        assert_eq!((stored_ids(&store).await, replica.ring.active_id()), (vec![1], 1));
    }

    async fn addresses_follow_the_fourteen_day_rule_through_a_year_of_rotations(store) {
        let mut random = Random::new(accelerated::seed(77));
        let mut store = store;
        let mut replica = Replica::with_rotation(&store, 30).await;
        let mut signed: Vec<(String, OffsetDateTime)> = Vec::new();
        let end = store.now() + A_YEAR * u32::try_from(accelerated::scaled(1)).unwrap_or(1);
        let mut most_keys = 0;
        let mut passes = 0;
        while store.now() < end {
            store.clock.advance(HOUR * u32::try_from(random.in_range(3..40)).unwrap_or(3));
            replica.pass().await;
            signed.push((replica.sign(&store), store.now()));
            for (address, at) in &signed {
                let is_valid = store.now() - hour_of(*at) <= MAX_TOKEN_AGE;
                assert_eq!(replica.verifies(&store, address), is_valid, "signed {at}, now {}", store.now());
            }

            signed.retain(|(_, at)| store.now() - *at <= MAX_TOKEN_AGE + DAY);
            most_keys = most_keys.max(stored(&store).await.len());
            passes += 1;
            if passes % 100 == 0 {
                store = store.reopen().await;
                replica = Replica::with_rotation(&store, 30).await;
            }
        }

        assert!((2..=3).contains(&most_keys), "{most_keys}");
        let (address, at) = signed.last().expect("addresses were signed");
        for (now, is_valid) in [
            (hour_of(*at) + MAX_TOKEN_AGE, true),
            (hour_of(*at) + MAX_TOKEN_AGE + Duration::from_secs(1), false),
        ] {
            assert_eq!(replica.tokens.decode(address, now, MAX_TOKEN_AGE).is_some(), is_valid, "{now}");
        }

        replica.rotate_now(true).await.expect("the keys are rotated");
        assert!(!replica.verifies(&store, address));
    }
}

fn hour_of(at: OffsetDateTime) -> OffsetDateTime {
    at.replace_nanosecond(0)
        .and_then(|at| at.replace_second(0))
        .and_then(|at| at.replace_minute(0))
        .expect("the start of an hour exists")
}

#[test]
fn a_rotation_period_must_leave_room_for_the_keys_that_are_kept() {
    for (days, srs_days) in [(0, 21), (7, 21), (90, 21), (365, 21), (0, 365)] {
        assert_eq!(check_rotation(days, srs_days), Ok(()), "{days} {srs_days}");
    }

    for (days, srs_days, part) in [
        (6, 21, "between 7 and 365"),
        (366, 21, "between 7 and 365"),
        (7, 120, "too short for Inbound:Srs:MaxAgeDays"),
    ] {
        let problem = check_rotation(days, srs_days).expect_err("the period is refused");
        assert!(problem.contains(part), "{problem}");
    }

    assert_eq!((retention_days(21), retention_days(3)), (22, 15));
}
