use std::collections::{BTreeMap, HashMap, VecDeque};
use std::future::Future;
use std::net::IpAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use aws_lc_rs::hmac::{self, HMAC_SHA256};
use aws_lc_rs::rand;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::clock::Clock;
use eggmail_core::hex;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_storage::records::{AuthFailureCount, Setting};
use eggmail_storage::stores::config::ConfigStore;
use eggmail_storage::stores::replicas::ReplicaCoordination;
use eggmail_storage::{StorageError, text};
use time::OffsetDateTime;
use tokio::time::timeout;

use crate::creation_lease::find_or_create;
use crate::error::{Result, ServerError};
use crate::settings::stored::scalar;

pub const KEY_SETTING: &str = "auth.throttle.key";
const LEASE_NAME: &str = "auth-throttle-key";
const KEY_BYTES: usize = 32;
const SHARED_CALL_TIMEOUT: Duration = Duration::from_secs(2);
const TIME_BETWEEN_WARNINGS: Duration = Duration::from_mins(1);
const BUCKETS_PER_WINDOW: i64 = 15;

#[derive(Debug, Clone, Copy)]
pub struct AuthThrottleOptions {
    pub max_failures: usize,
    pub window: Duration,
    pub max_keys: usize,
}

impl Default for AuthThrottleOptions {
    fn default() -> Self {
        Self { max_failures: 10, window: Duration::from_mins(15), max_keys: 100_000 }
    }
}

#[derive(Debug, Clone, Default)]
pub struct LockoutCheck {
    pub retry_after: Option<Duration>,
    digests_with_failures: Vec<String>,
}

impl LockoutCheck {
    pub fn is_locked_out(&self) -> bool {
        self.retry_after.is_some()
    }

    pub fn has_failures(&self) -> bool {
        !self.digests_with_failures.is_empty()
    }
}

#[derive(Clone)]
pub struct SharedFailures {
    coordination: ReplicaCoordination,
    digest_key: hmac::Key,
}

impl SharedFailures {
    pub fn new(coordination: ReplicaCoordination, digest_key: &[u8]) -> Self {
        Self { coordination, digest_key: hmac::Key::new(HMAC_SHA256, digest_key) }
    }

    pub fn digests(&self, keys: &[&str]) -> Vec<String> {
        let digest = |key: &&str| hex::encode(hmac::sign(&self.digest_key, key.to_lowercase().as_bytes()).as_ref());
        keys.iter().map(digest).collect()
    }
}

pub struct AuthThrottle {
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    options: AuthThrottleOptions,
    shared: Option<SharedFailures>,
    failures: Mutex<HashMap<String, VecDeque<OffsetDateTime>>>,
    warned_at: Mutex<Option<Duration>>,
}

impl AuthThrottle {
    pub fn new(
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
        options: AuthThrottleOptions,
        shared: Option<SharedFailures>,
    ) -> Self {
        Self { clock, log, options, shared, failures: Mutex::default(), warned_at: Mutex::default() }
    }

    pub fn is_shared(&self) -> bool {
        self.shared.is_some()
    }

    pub fn tracked_keys(&self) -> usize {
        self.failures().len()
    }

    pub async fn check(&self, keys: &[&str]) -> LockoutCheck {
        if let Some(shared) = &self.shared {
            let first_bucket = self.first_bucket(self.clock.now());
            let digests = shared.digests(keys);
            match in_time(shared.coordination.auth_failures(&digests, first_bucket)).await {
                Ok(counts) => return self.judge(&counts),
                Err(error) => self.warn_of_fallback(&error),
            }
        }

        LockoutCheck { retry_after: self.local_wait(keys), digests_with_failures: Vec::new() }
    }

    pub async fn record_failure(&self, keys: &[&str]) {
        let now = self.clock.now();
        self.record_locally(keys, now);
        let Some(shared) = self.shared.clone() else {
            return;
        };
        let (digests, bucket, first_bucket) = (shared.digests(keys), self.bucket_of(now), self.first_bucket(now));
        let add = async move { shared.coordination.add_auth_failures(&digests, bucket, first_bucket).await };
        self.finish_even_if_the_caller_leaves(add).await;
    }

    pub async fn record_success(&self, check: &LockoutCheck, keys: &[&str]) {
        {
            let mut failures = self.failures();
            for key in keys {
                failures.remove(&key.to_lowercase());
            }
        }

        let Some(shared) = self.shared.clone() else {
            return;
        };
        let mut digests = shared.digests(keys);
        digests.retain(|digest| check.digests_with_failures.contains(digest));
        if !digests.is_empty() {
            let clear = async move { shared.coordination.clear_auth_failures(&digests).await };
            self.finish_even_if_the_caller_leaves(clear).await;
        }
    }

    async fn finish_even_if_the_caller_leaves(
        &self,
        work: impl Future<Output = Result<(), StorageError>> + Send + 'static,
    ) {
        match tokio::spawn(in_time(work)).await {
            Ok(Ok(())) => {}
            Ok(Err(error)) => self.warn_of_fallback(&error),
            Err(error) => self.warn_of_fallback(&ServerError::new("A task stopped.").caused_by(error)),
        }
    }

    fn judge(&self, counts: &[AuthFailureCount]) -> LockoutCheck {
        let mut by_key: BTreeMap<&str, BTreeMap<i64, i64>> = BTreeMap::new();
        for count in counts {
            *by_key.entry(&count.key_digest).or_default().entry(count.bucket).or_default() += count.count;
        }

        let waits = by_key.values().filter_map(|buckets| self.wait_for(buckets));
        LockoutCheck {
            retry_after: waits.max(),
            digests_with_failures: by_key.keys().map(|digest| (*digest).to_owned()).collect(),
        }
    }

    fn wait_for(&self, buckets: &BTreeMap<i64, i64>) -> Option<Duration> {
        let budget = i64::try_from(self.options.max_failures).unwrap_or(i64::MAX);
        let mut remaining: i64 = buckets.values().sum();
        if remaining < budget {
            return None;
        }

        let shortest = Duration::from_secs(1);
        for (bucket, count) in buckets {
            remaining -= count;
            if remaining < budget {
                let bucket_end = (bucket + 1) * self.bucket_seconds() + self.window_seconds();
                let wait = bucket_end - self.clock.now().unix_timestamp();
                return Some(Duration::from_secs(u64::try_from(wait).unwrap_or(0)).max(shortest));
            }
        }

        Some(shortest)
    }

    fn local_wait(&self, keys: &[&str]) -> Option<Duration> {
        let now = self.clock.now();
        let mut failures = self.failures();
        let mut longest = None;
        for key in keys {
            let Some(times) = failures.get_mut(&key.to_lowercase()) else {
                continue;
            };
            self.forget_old(times, now);
            if times.len() >= self.options.max_failures {
                let until = times.front().map(|oldest| *oldest + self.options.window);
                let wait = until.and_then(|until| Duration::try_from(until - now).ok()).unwrap_or_default();
                longest = longest.max(Some(wait));
            }
        }

        longest
    }

    fn record_locally(&self, keys: &[&str], now: OffsetDateTime) {
        let keys: Vec<_> = keys.iter().map(|key| key.to_lowercase()).collect();
        let mut failures = self.failures();
        if keys.iter().any(|key| !failures.contains_key(key)) {
            self.make_room(&mut failures, now);
        }

        for key in keys {
            let times = failures.entry(key).or_default();
            self.forget_old(times, now);
            if times.len() >= self.options.max_failures {
                times.pop_front();
            }

            times.push_back(now);
        }
    }

    fn make_room(&self, failures: &mut HashMap<String, VecDeque<OffsetDateTime>>, now: OffsetDateTime) {
        if failures.len() >= self.options.max_keys {
            failures.retain(|_, times| {
                self.forget_old(times, now);
                !times.is_empty()
            });
        }

        if failures.len() >= self.options.max_keys {
            failures.retain(|_, times| times.len() > 1);
        }

        if failures.len() >= self.options.max_keys {
            keep_newest_half(failures);
        }
    }

    fn forget_old(&self, times: &mut VecDeque<OffsetDateTime>, now: OffsetDateTime) {
        while times.front().is_some_and(|oldest| now - *oldest >= self.options.window) {
            times.pop_front();
        }
    }

    fn failures(&self) -> MutexGuard<'_, HashMap<String, VecDeque<OffsetDateTime>>> {
        self.failures.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn window_seconds(&self) -> i64 {
        i64::try_from(self.options.window.as_secs()).unwrap_or(i64::MAX)
    }

    fn bucket_seconds(&self) -> i64 {
        (self.window_seconds() / BUCKETS_PER_WINDOW).max(1)
    }

    fn bucket_of(&self, at: OffsetDateTime) -> i64 {
        at.unix_timestamp() / self.bucket_seconds()
    }

    fn first_bucket(&self, now: OffsetDateTime) -> i64 {
        ((now.unix_timestamp() - self.window_seconds()) / self.bucket_seconds()).max(0)
    }

    fn warn_of_fallback(&self, error: &(dyn std::error::Error + 'static)) {
        let now = self.clock.monotonic();
        let mut warned_at = self.warned_at.lock().unwrap_or_else(PoisonError::into_inner);
        if warned_at.is_some_and(|at| now.saturating_sub(at) < TIME_BETWEEN_WARNINGS) {
            return;
        }

        *warned_at = Some(now);
        let message = "the shared failed-login counts are unavailable; this process counts failures on its own until \
                       the database is back";
        self.log.write(LogLevel::Warning, "auth", message, Some(error));
    }
}

fn keep_newest_half(failures: &mut HashMap<String, VecDeque<OffsetDateTime>>) {
    let mut last_failures: Vec<_> = failures.values().filter_map(|times| times.back().copied()).collect();
    let middle = last_failures.len() / 2;
    let median = *last_failures.select_nth_unstable(middle).1;
    failures.retain(|_, times| times.back().is_some_and(|last| *last > median));
}

async fn in_time<T>(work: impl Future<Output = Result<T, StorageError>>) -> Result<T, ServerError> {
    match timeout(SHARED_CALL_TIMEOUT, work).await {
        Ok(result) => result.map_err(ServerError::from),
        Err(_) => Err(ServerError::new("The database did not answer within 2 seconds.")),
    }
}

pub fn user_key(user_name: &str) -> String {
    format!("user:{}", text::normalize_name(user_name))
}

pub fn mail_account_key(client: IpAddr, user_name: &str) -> String {
    format!("mail:{}:{}", client.to_canonical(), text::normalize_name(user_name))
}

pub async fn load_or_create_key(
    config: &ConfigStore,
    secrets: &dyn SecretProtector,
    clock: &dyn Clock,
) -> Result<Vec<u8>> {
    let find = || async {
        let settings = config.settings(None).await?;
        let stored = settings.iter().find(|setting| setting.key == KEY_SETTING && setting.tenant_id.is_none());
        let protected = stored.and_then(|setting| STANDARD.decode(scalar(&setting.value_json)?).ok());
        let key = protected.and_then(|key| secrets.unprotect(&key, SecretPurpose::AuthThrottleKey).ok());
        Ok(key.filter(|key| key.len() == KEY_BYTES))
    };
    let create = || async {
        let mut key = vec![0; KEY_BYTES];
        rand::fill(&mut key).map_err(|_| ServerError::new("The operating system provides no random bytes."))?;
        let protected = STANDARD.encode(secrets.protect(&key, SecretPurpose::AuthThrottleKey)?);
        let setting = Setting {
            key: KEY_SETTING.to_owned(),
            tenant_id: None,
            value_json: serde_json::Value::String(protected).to_string(),
            updated_at: clock.now(),
        };
        config.set_setting(&setting).await?;
        Ok(key)
    };
    find_or_create(config, clock, LEASE_NAME, find, create).await
}
