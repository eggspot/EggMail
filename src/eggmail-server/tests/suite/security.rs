use std::collections::HashSet;
use std::num::NonZeroU32;
use std::pin::pin;
use std::sync::Arc;
use std::time::Duration;

use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use eggmail_core::LogLevel;
use eggmail_server::security::api_keys::{self, KeyKind};
use eggmail_server::security::auth_throttle::{
    AuthThrottle, AuthThrottleOptions, KEY_SETTING, LockoutCheck, SharedFailures, load_or_create_key,
};
use eggmail_server::security::passwords::{self, HashingPlace, hashing_places};
use eggmail_storage::records::Setting;
use eggmail_testkit::{ManualClock, PlainSecrets, RecordedLog};
use tokio::time::timeout;

use crate::stores::{HOUR, MINUTE, START, TestStore, together};

const DIGEST_KEY: [u8; 32] = [7; 32];
const EVERY_BUCKET: i64 = 0;
const LOCKOUT_ROUNDS: usize = 20;

fn few_iterations() -> NonZeroU32 {
    NonZeroU32::new(2000).expect("not zero")
}

#[test]
fn a_password_is_stored_as_a_salted_hash() {
    let hash = passwords::hash_with("correct horse", few_iterations());
    assert!(hash.starts_with("pbkdf2-sha256$2000$"), "{hash}");
    assert!(passwords::verify("correct horse", &hash));
    assert!(!passwords::verify("Correct horse", &hash));
    assert_ne!(passwords::hash_with("correct horse", few_iterations()), hash);
    assert!(passwords::needs_new_hash(&hash));
    let stronger = passwords::ITERATIONS.checked_add(1).expect("a number of iterations");
    assert!(!passwords::needs_new_hash(&passwords::hash_with("x", stronger)));

    let damaged = [
        "",
        "garbage",
        "x",
        "plain:x",
        "md5$1000$AAAA$AAAA",
        "pbkdf2-sha256$1000$AAAA",
        "pbkdf2-sha256$1000$$",
        "pbkdf2-sha256$-1$AAAAAAAAAAAAAAAAAAAAAA==$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
        "pbkdf2-sha256$2000$!!$!!",
        "pbkdf2-sha256$1$AAAAAAAAAAAAAAAAAAAAAA==$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
        "pbkdf2-sha256$0$AAAAAAAAAAAAAAAAAAAAAA==$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=",
    ];
    for stored in damaged {
        assert!(!passwords::verify("x", stored) && !passwords::verify("", stored), "{stored}");
        assert!(passwords::needs_new_hash(stored), "{stored}");
    }
}

#[test]
fn a_password_that_has_to_be_changed_still_opens_the_account() {
    let hash = passwords::hash_with("temporary", few_iterations());
    assert!(!passwords::requires_change(&hash));
    let marked = passwords::with_change_required(&hash);
    assert!(passwords::requires_change(&marked) && passwords::verify("temporary", &marked));
    assert_eq!(passwords::with_change_required(&marked), marked);
}

#[tokio::test]
async fn an_unknown_user_costs_a_check_and_never_passes() {
    let hash = passwords::hash_with("x", few_iterations());
    let place = HashingPlace::take().await;
    assert!(place.verify("x".to_owned(), Some(hash)).await);
    assert!(!place.verify("dummy-password-for-timing".to_owned(), None).await);
}

#[tokio::test]
async fn passwords_are_checked_at_a_limited_number_of_places() {
    let mut taken = Vec::new();
    for _ in 0..hashing_places() {
        taken.push(HashingPlace::take().await);
    }

    let mut next = pin!(HashingPlace::take());
    assert!(timeout(Duration::from_millis(50), &mut next).await.is_err());
    taken.pop();
    assert!(next.await.hash("x".to_owned()).await.is_some());
}

#[test]
fn an_api_key_is_recognized_by_its_form_and_found_by_its_digest() {
    let key = api_keys::generate(KeyKind::Tenant);
    assert!(key.token.starts_with("egm_") && key.token.starts_with(&key.display_prefix));
    assert_eq!(api_keys::digest_of(&key.token), key.digest);
    assert_ne!(api_keys::digest_of(&format!("{}x", key.token)), key.digest);
    assert_ne!(api_keys::generate(KeyKind::Tenant).token, key.token);
    let secret = "A".repeat(43);
    for token in [
        "",
        "egm_",
        "egm_short",
        &format!("sk_{}", "a".repeat(53)),
        &format!("{}x", key.token),
        &format!("egm_AAAAAAAA_{}", &secret[1..]),
        &format!("egm_AAAAAAAA_{secret}\n"),
        &format!(" egm_AAAAAAAA_{secret}"),
        &format!("EGM_AAAAAAAA_{secret}"),
        &format!("egm_AAAAAAAAx{secret}"),
        &format!("egm_AAAAAAAA_{}\u{661}A", &secret[2..]),
        &format!("egm_AAAAAAAA_{}\u{661}", &secret[2..]),
        &format!("egm_AAAAAAAA_{}+/", &secret[2..]),
        &format!("egm_AAAAAAAA_{}\0A", &secret[2..]),
    ] {
        assert_eq!(KeyKind::of_token(token), None, "{token}");
    }

    let admin_key = api_keys::generate(KeyKind::Admin);
    assert!(admin_key.token.starts_with("egma_") && admin_key.token.starts_with(&admin_key.display_prefix));
    for (kind, prefix) in [
        (KeyKind::Tenant, "egm_"),
        (KeyKind::Admin, "egma_"),
        (KeyKind::Person, "egmt_"),
        (KeyKind::Agent, "egmk_"),
        (KeyKind::AgentAccess, "egmo_"),
        (KeyKind::AgentRefresh, "egmr_"),
        (KeyKind::LinkedServer, "egml_"),
    ] {
        let token = api_keys::generate(kind).token;
        assert!(token.starts_with(prefix), "{token}");
        assert_eq!(KeyKind::of_token(&token), Some(kind), "{token}");
    }
}

#[test]
fn a_derived_key_is_always_the_same_and_needs_the_secret() {
    let derived = |secret: &[u8], from: &str| api_keys::derived(KeyKind::AgentRefresh, secret, from);
    let key = derived(&[1; 32], "egmr_first");
    assert_eq!(KeyKind::of_token(&key.token), Some(KeyKind::AgentRefresh), "{}", key.token);
    assert_eq!(key.digest, api_keys::digest_of(&key.token));
    assert_eq!(derived(&[1; 32], "egmr_first").token, key.token);
    for other in [derived(&[2; 32], "egmr_first"), derived(&[1; 32], "egmr_second")] {
        assert_ne!(other.token, key.token);
    }
}

#[test]
fn a_new_api_key_is_random_and_never_repeats() {
    let mut seen = HashSet::new();
    for _ in 0..5000 {
        let key = api_keys::generate(KeyKind::Tenant);
        assert_eq!(KeyKind::of_token(&key.token), Some(KeyKind::Tenant), "{}", key.token);
        assert_eq!(key.display_prefix.len(), 12);
        let secret = &key.token[13..];
        assert_eq!(URL_SAFE_NO_PAD.decode(secret).expect("base64").len(), 32);
        assert!(seen.insert(secret.to_owned()) && seen.insert(key.display_prefix));
    }
}

struct Process {
    clock: Arc<ManualClock>,
    log: Arc<RecordedLog>,
}

impl Process {
    fn new() -> Self {
        Self { clock: Arc::new(ManualClock::starting_at(START)), log: Arc::default() }
    }

    fn throttle(&self, options: AuthThrottleOptions) -> AuthThrottle {
        AuthThrottle::new(Arc::clone(&self.clock) as _, Arc::clone(&self.log) as _, options, None)
    }
}

async fn is_locked_out(throttle: &AuthThrottle, keys: &[&str]) -> bool {
    throttle.check(keys).await.is_locked_out()
}

#[tokio::test]
async fn too_many_failures_lock_a_key_until_the_oldest_leaves_the_window() {
    let process = Process::new();
    let options = AuthThrottleOptions { max_failures: 3, window: 10 * MINUTE, ..AuthThrottleOptions::default() };
    let throttle = process.throttle(options);
    assert!(!throttle.is_shared());
    let address = "1.2.3.4";
    for user in ["alice", "alice", "bob"] {
        assert!(!is_locked_out(&throttle, &[address, user]).await, "{user}");
        throttle.record_failure(&[address, user]).await;
        process.clock.advance(MINUTE);
    }

    let wait = throttle.check(&[address]).await.retry_after;
    assert_eq!(wait, Some(7 * MINUTE));
    assert!(!is_locked_out(&throttle, &["alice"]).await);
    assert!(is_locked_out(&throttle, &["alice", address]).await);
    process.clock.advance(7 * MINUTE + Duration::from_secs(1));
    assert!(!is_locked_out(&throttle, &[address]).await);

    for _ in 0..3 {
        throttle.record_failure(&["X"]).await;
    }

    assert!(is_locked_out(&throttle, &["x"]).await);
    throttle.record_success(&LockoutCheck::default(), &["x"]).await;
    assert!(!is_locked_out(&throttle, &["x"]).await);
}

#[tokio::test]
async fn an_older_count_makes_room_for_newer_ones() {
    let process = Process::new();
    let options = AuthThrottleOptions { max_failures: 2, max_keys: 4, ..AuthThrottleOptions::default() };
    let throttle = process.throttle(options);
    for user in ["a", "b", "c", "d", "e"] {
        process.clock.advance(MINUTE);
        throttle.record_failure(&[user]).await;
        throttle.record_failure(&[user]).await;
    }

    assert!(!is_locked_out(&throttle, &["a"]).await);
    for user in ["d", "e"] {
        assert!(is_locked_out(&throttle, &[user]).await, "{user}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_counts_of_a_process_are_bounded() {
    let options = AuthThrottleOptions { max_failures: 1_000_000, max_keys: 500, ..AuthThrottleOptions::default() };
    let throttle = Arc::new(Process::new().throttle(options));
    let workers = (0..8).map(|worker| {
        let throttle = Arc::clone(&throttle);
        tokio::spawn(async move {
            for count in 0..5000 {
                let key = format!("key{worker}-{}", count % 800);
                throttle.record_failure(&[&key]).await;
                throttle.check(&[&key]).await;
            }
        })
    });
    for worker in workers.collect::<Vec<_>>() {
        worker.await.expect("the worker finishes");
    }

    assert!(throttle.tracked_keys() <= options.max_keys, "{}", throttle.tracked_keys());
}

fn shared_failures(store: &TestStore) -> SharedFailures {
    SharedFailures::new(store.coordination.clone().expect("replicas share this store"), &DIGEST_KEY)
}

fn replica(store: &TestStore, max_failures: usize) -> AuthThrottle {
    let options = AuthThrottleOptions { max_failures, ..AuthThrottleOptions::default() };
    let shared = store.coordination.is_some().then(|| shared_failures(store));
    AuthThrottle::new(Arc::clone(&store.clock) as _, Arc::clone(&store.log) as _, options, shared)
}

on_sqlite_store! {
    async fn one_process_on_sqlite_counts_on_its_own(store) {
        let (throttle, another) = (replica(&store, 5), replica(&store, 5));
        assert!(!throttle.is_shared());
        for _ in 0..5 {
            throttle.record_failure(&["203.0.113.9"]).await;
        }

        assert!(is_locked_out(&throttle, &["203.0.113.9"]).await);
        assert!(!is_locked_out(&another, &["203.0.113.9"]).await);
    }
}

on_postgres_store! {
    async fn all_replicas_share_one_budget(store) {
        let replicas = [replica(&store, 5), replica(&store, 5)];
        let (address, user) = ("203.0.113.9", "user:alice");
        for count in 0..5 {
            let replica = &replicas[count % 2];
            assert!(!is_locked_out(replica, &[address, user]).await, "{count}");
            replica.record_failure(&[address, user]).await;
        }

        for replica in &replicas {
            assert!(replica.is_shared());
            assert!(is_locked_out(replica, &[address]).await);
            assert!(is_locked_out(replica, &["198.51.100.1", user]).await);
            assert!(!is_locked_out(replica, &["198.51.100.1", "user:bob"]).await);
        }
    }

    async fn a_success_clears_the_user_everywhere_but_not_the_address(store) {
        let (first, second) = (replica(&store, 5), replica(&store, 5));
        for _ in 0..5 {
            first.record_failure(&["ip-1", "user:alice"]).await;
            second.record_failure(&["ip-2", "user:bob"]).await;
        }

        let check = first.check(&["ip-3", "user:bob"]).await;
        assert!(check.is_locked_out());
        first.record_success(&check, &["user:bob"]).await;
        assert!(!second.check(&["user:bob"]).await.has_failures());
        assert!(is_locked_out(&second, &["ip-2"]).await);
        assert!(is_locked_out(&second, &["user:alice"]).await);
    }

    async fn a_lockout_ends_within_a_bucket_of_the_oldest_failure_leaving(store) {
        let (first, second) = (replica(&store, 3), replica(&store, 3));
        first.record_failure(&["ip-1"]).await;
        store.clock.advance(5 * MINUTE);
        second.record_failure(&["ip-1"]).await;
        first.record_failure(&["ip-1"]).await;
        let wait = second.check(&["ip-1"]).await.retry_after.expect("the address is locked out");
        assert!((10 * MINUTE..=11 * MINUTE).contains(&wait), "{wait:?}");
        store.clock.advance(wait);
        let check = first.check(&["ip-1"]).await;
        assert!(!check.is_locked_out() && check.has_failures());
    }

    async fn a_key_is_locked_out_in_every_one_of_many_rounds_and_old_counts_are_dropped(store) {
        let replicas = [replica(&store, 5), replica(&store, 5)];
        let keys = ["203.0.113.9", "user:alice"];
        for round in 0..LOCKOUT_ROUNDS {
            for count in 0..5 {
                let replica = &replicas[count % 2];
                assert!(!is_locked_out(replica, &keys).await, "failure {count} of round {round}");
                replica.record_failure(&keys).await;
                store.clock.advance(Duration::from_secs(7));
            }

            for replica in &replicas {
                let wait = replica.check(&keys).await.retry_after.expect("the key is locked out");
                assert!(wait <= 16 * MINUTE, "{wait:?} in round {round}");
            }

            store.clock.advance(10 * HOUR);
            assert!(!is_locked_out(&replicas[round % 2], &keys).await, "round {round}");
        }

        replicas[0].record_failure(&["203.0.113.10"]).await;
        let digests = shared_failures(&store).digests(&keys);
        let coordination = store.coordination.clone().expect("replicas share this store");
        let counts = coordination.auth_failures(&digests, EVERY_BUCKET).await.expect("the counts are readable");
        assert!(counts.is_empty(), "{counts:?}");
    }

    async fn a_database_that_is_down_leaves_the_counts_of_the_process(store) {
        let throttle = replica(&store, 3);
        store.storage.close().await;
        assert!(!is_locked_out(&throttle, &["ip-1"]).await);
        for _ in 0..3 {
            throttle.record_failure(&["ip-1"]).await;
        }

        let check = throttle.check(&["ip-1"]).await;
        assert!(check.is_locked_out());
        throttle.record_success(&check, &["ip-1"]).await;
        assert!(!is_locked_out(&throttle, &["ip-1"]).await);
        let warnings = store.log.at(LogLevel::Warning).into_iter().filter(|entry| entry.source == "auth");
        assert_eq!(warnings.count(), 1);
    }

    async fn failures_are_stored_as_keyed_digests(store) {
        let throttle = replica(&store, 5);
        throttle.record_failure(&["user:Alice@Example.COM", "2001:DB8::1"]).await;
        throttle.record_failure(&["user:alice@example.com"]).await;
        let shared = shared_failures(&store);
        let digests = shared.digests(&["user:alice@example.com", "2001:db8::1"]);
        let is_digest = |digest: &String| digest.len() == 64 && digest.bytes().all(|byte| byte.is_ascii_hexdigit());
        assert!(digests.iter().all(is_digest), "{digests:?}");

        let coordination = store.coordination.clone().expect("replicas share this store");
        let counts = coordination.auth_failures(&digests, EVERY_BUCKET).await.expect("the counts are readable");
        let count_of = |digest: &String| {
            counts.iter().filter(|count| count.key_digest == *digest).map(|count| count.count).sum::<i64>()
        };
        assert_eq!((count_of(&digests[0]), count_of(&digests[1])), (2, 1));
        let under_another_key = SharedFailures::new(coordination, &[8; 32]).digests(&["2001:db8::1"]);
        assert_ne!(under_another_key[0], digests[1]);
    }
}

on_both_stores! {
    async fn the_digest_key_is_made_once_and_stored_protected(store) {
        let load = || load_or_create_key(&store.config, &PlainSecrets, &*store.clock);
        let mut keys = Vec::new();
        for key in together((0..6).map(|_| load())).await {
            keys.push(key.expect("the key loads"));
        }

        assert_eq!(keys[0].len(), 32);
        assert!(keys.iter().all(|key| *key == keys[0]));
        let settings = store.config.settings(None).await.expect("the settings are readable");
        let stored = settings.iter().find(|setting| setting.key == KEY_SETTING).expect("the key is stored");
        assert!(!stored.value_json.contains(&STANDARD.encode(&keys[0])));
    }

    async fn a_digest_key_that_cannot_be_read_is_replaced(store) {
        for value_json in ["\"AAAA\"", "{\"Protected\":\"AAAA\"}", "7"] {
            let setting = Setting {
                key: KEY_SETTING.to_owned(),
                tenant_id: None,
                value_json: value_json.to_owned(),
                updated_at: store.now(),
            };
            store.config.set_setting(&setting).await.expect("the setting is saved");
            let key = load_or_create_key(&store.config, &PlainSecrets, &*store.clock).await.expect("a key is made");
            let again = load_or_create_key(&store.config, &PlainSecrets, &*store.clock).await.expect("it loads");
            assert_eq!((key.len(), &again), (32, &key), "{value_json}");
        }
    }
}
