use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_dsn::KeyRing;
use eggmail_storage::StorageError;
use eggmail_storage::records::VerpKey;
use eggmail_storage::stores::config::ConfigStore;
use time::OffsetDateTime;
use tokio::sync::Mutex;
use tokio::time::{MissedTickBehavior, interval, sleep};
use zeroize::Zeroizing;

use crate::creation_lease::find_or_create;
use crate::error::{Result, ServerError};

pub const MAX_BOUNCE_TOKEN_AGE_DAYS: u32 = 14;
pub const PENDING_PERIOD: Duration = Duration::from_hours(1);
pub const RELOAD_INTERVAL: Duration = Duration::from_mins(10);
const SHORTEST_ROTATION_DAYS: u32 = 7;
const LONGEST_ROTATION_DAYS: u32 = 365;
const MAX_KEYS: u8 = 16;
const FIRST_KEY_ID: u8 = 1;
const LEASE_NAME: &str = "verp-keys";
const LEASE: Duration = Duration::from_secs(30);
const LEASE_ATTEMPTS: usize = 50;
const LEASE_RETRY: Duration = Duration::from_millis(100);
const LOG_SOURCE: &str = "verp";

pub fn retention_days(srs_max_age_days: u32) -> u32 {
    MAX_BOUNCE_TOKEN_AGE_DAYS.max(srs_max_age_days) + 1
}

pub fn check_rotation(rotation_days: u32, srs_max_age_days: u32) -> Result<(), String> {
    if rotation_days == 0 {
        return Ok(());
    }

    if !(SHORTEST_ROTATION_DAYS..=LONGEST_ROTATION_DAYS).contains(&rotation_days) {
        return Err(format!(
            "Secrets:VerpKeyRotationDays must be 0 (off) or between {SHORTEST_ROTATION_DAYS} and \
             {LONGEST_ROTATION_DAYS}."
        ));
    }

    let kept_days = retention_days(srs_max_age_days);
    if kept_days.div_ceil(rotation_days) + 2 > u32::from(MAX_KEYS) {
        return Err(format!(
            "Secrets:VerpKeyRotationDays ({rotation_days}) is too short for Inbound:Srs:MaxAgeDays \
             ({srs_max_age_days}): retired keys are kept {kept_days} days and at most {MAX_KEYS} keys can exist at \
             once. Raise the period or lower the SRS age."
        ));
    }

    Ok(())
}

pub fn signing_key(keys: &[VerpKey], now: OffsetDateTime) -> Option<&VerpKey> {
    let usable = keys.iter().filter(|key| key.retired_at.is_none() && key.activates_at <= now);
    usable.max_by_key(|key| (key.activates_at, key.key_id))
}

pub async fn load_or_create(
    config: &ConfigStore,
    secrets: &dyn SecretProtector,
    clock: &dyn Clock,
) -> Result<KeyRing> {
    let find = async || {
        let keys = config.verp_keys().await?;
        Ok((!keys.is_empty()).then_some(keys))
    };
    let create = async || {
        let first = new_key(FIRST_KEY_ID, secrets, clock.now(), OffsetDateTime::UNIX_EPOCH)?;
        config.add_verp_keys(std::slice::from_ref(&first)).await?;
        Ok(vec![first])
    };
    let keys = find_or_create(config, clock, LEASE_NAME, find, create).await?;
    let signing = signing_key(&keys, clock.now())
        .ok_or_else(|| ServerError::new("No bounce key can sign: every key is retired or not active yet."))?;
    KeyRing::new(&opened(&keys, secrets)?, signing.key_id)
        .map_err(|error| ServerError::new(error.to_string()).caused_by(error))
}

fn new_key(
    key_id: u8,
    secrets: &dyn SecretProtector,
    now: OffsetDateTime,
    activates_at: OffsetDateTime,
) -> Result<VerpKey> {
    let key = Zeroizing::new(KeyRing::generate_key());
    let key_protected = secrets.protect(&key, SecretPurpose::VerpKey)?;
    Ok(VerpKey { key_id, key_protected, created_at: now, activates_at, retired_at: None })
}

fn opened(keys: &[VerpKey], secrets: &dyn SecretProtector) -> Result<Vec<(u8, Vec<u8>)>> {
    let open = |key: &VerpKey| match secrets.unprotect(&key.key_protected, SecretPurpose::VerpKey) {
        Ok(plain) => Ok((key.key_id, plain)),
        Err(error) => Err(ServerError::new(format!(
            "The bounce key {} cannot be opened with this key ring ({error}). The key ring of the deployment, and \
             what protects it, must be the ones the key was created with.",
            key.key_id
        ))
        .caused_by(error)),
    };
    keys.iter().map(open).collect()
}

pub struct BounceKeyRotation {
    config: ConfigStore,
    secrets: Arc<dyn SecretProtector>,
    ring: Arc<KeyRing>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    period: Option<Duration>,
    retention: Duration,
    loaded: Mutex<Option<String>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BounceKeysRotated {
    pub key_id: u8,
    pub signs_from: OffsetDateTime,
    pub retired: Vec<u8>,
    pub deleted: Vec<u8>,
    pub other_replicas_by: OffsetDateTime,
}

#[derive(Debug)]
pub enum RotationRefusal {
    Busy,
    NoFreeKeyId,
    Failed(ServerError),
}

impl From<ServerError> for RotationRefusal {
    fn from(error: ServerError) -> Self {
        Self::Failed(error)
    }
}

impl From<StorageError> for RotationRefusal {
    fn from(error: StorageError) -> Self {
        Self::Failed(error.into())
    }
}

impl BounceKeyRotation {
    pub fn new(
        config: ConfigStore,
        secrets: Arc<dyn SecretProtector>,
        ring: Arc<KeyRing>,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
        rotation_days: u32,
        srs_max_age_days: u32,
    ) -> Self {
        let days = |count: u32| Duration::from_hours(u64::from(count) * 24);
        Self {
            config,
            secrets,
            ring,
            clock,
            log,
            period: (rotation_days > 0).then(|| days(rotation_days)),
            retention: days(retention_days(srs_max_age_days)),
            loaded: Mutex::default(),
        }
    }

    pub async fn run(&self) {
        let mut ticks = interval(RELOAD_INTERVAL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.run_once().await {
                self.log.write(
                    LogLevel::Warning,
                    LOG_SOURCE,
                    "the bounce keys could not be rotated or reloaded; the keys in use stay as they are and it is \
                     tried again in 10 minutes",
                    Some(&error),
                );
            }
        }
    }

    pub async fn run_once(&self) -> Result<()> {
        let mut loaded = self.loaded.lock().await;
        let now = self.clock.now();
        let mut keys = self.config.verp_keys().await?;
        if self.needs_new_key(&keys, now) {
            keys = self.add_key(now).await?;
        }

        let Some(signing) = signing_key(&keys, now).cloned() else {
            let message = "no bounce key can sign (every key is retired or not active yet); the keys in use stay as \
                           they are";
            self.log.write(LogLevel::Error, LOG_SOURCE, message, None);
            return Ok(());
        };
        if self.retire_and_delete(&keys, &signing, now).await? {
            keys = self.config.verp_keys().await?;
        }

        let signing = signing_key(&keys, now).unwrap_or(&signing);
        self.load(&keys, signing, &mut loaded)
    }

    async fn retire_and_delete(&self, keys: &[VerpKey], signing: &VerpKey, now: OffsetDateTime) -> Result<bool> {
        let mut has_changed = false;
        for key in keys {
            let (id, kept_days) = (key.key_id, self.retention.as_secs() / 86_400);
            match key.retired_at {
                None => {
                    let is_replaced = id != signing.key_id
                        && key.activates_at <= signing.activates_at
                        && signing.activates_at + PENDING_PERIOD <= now;
                    if is_replaced && self.config.retire_verp_key(id, now).await? {
                        has_changed = true;
                        self.inform(&format!(
                            "bounce key {id} retired (key {} signs); it still verifies for {kept_days} days",
                            signing.key_id
                        ));
                    }
                }
                Some(retired_at) => {
                    if retired_at + self.retention <= now && self.config.delete_verp_key(id).await? {
                        has_changed = true;
                        self.inform(&format!("bounce key {id} deleted: the addresses it signed have expired"));
                    }
                }
            }
        }

        Ok(has_changed)
    }

    pub async fn rotate_now(self: &Arc<Self>, revokes_old_keys: bool) -> Result<BounceKeysRotated, RotationRefusal> {
        let rotation = Arc::clone(self);
        let finishes_even_if_the_caller_leaves =
            tokio::spawn(async move { rotation.rotate_under_lease(revokes_old_keys).await });
        finishes_even_if_the_caller_leaves
            .await
            .unwrap_or_else(|error| Err(ServerError::new("The rotation of the bounce keys stopped.").caused_by(error).into()))
    }

    async fn rotate_under_lease(&self, revokes_old_keys: bool) -> Result<BounceKeysRotated, RotationRefusal> {
        let owner = new_owner();
        for attempt in 1.. {
            if self.config.acquire_lease(LEASE_NAME, &owner, LEASE, self.clock.now()).await?.is_some() {
                break;
            }

            if attempt == LEASE_ATTEMPTS {
                return Err(RotationRefusal::Busy);
            }

            sleep(LEASE_RETRY).await;
        }

        let result = self.replace_signing_key(revokes_old_keys).await;
        self.config.release_lease(LEASE_NAME, &owner).await?;
        result
    }

    async fn replace_signing_key(&self, revokes_old_keys: bool) -> Result<BounceKeysRotated, RotationRefusal> {
        let now = self.clock.now();
        let keys = self.config.verp_keys().await?;
        let signing_id = signing_key(&keys, now).map_or(0, |key| key.key_id);
        let all_ids: Vec<u8> = keys.iter().map(|key| key.key_id).collect();
        let current_ids = || keys.iter().filter(|key| key.retired_at.is_none()).map(|key| key.key_id).collect();
        let free_when_revoked = || {
            let held: Vec<u8> = current_ids();
            revokes_old_keys.then(|| next_free_id(&held, signing_id)).flatten()
        };
        let id =
            next_free_id(&all_ids, signing_id).or_else(free_when_revoked).ok_or(RotationRefusal::NoFreeKeyId)?;

        let (mut retired, mut deleted) = (Vec::new(), Vec::new());
        let is_waiting = |key: &&VerpKey| key.retired_at.is_none() && key.activates_at > now;
        for old in keys.iter().filter(|key| is_waiting(key) || revokes_old_keys && key.retired_at.is_some()) {
            if self.config.delete_verp_key(old.key_id).await? {
                deleted.push(old.key_id);
            }
        }

        let new_key = new_key(id, &*self.secrets, now, now)?;
        self.config.add_verp_keys(&[new_key]).await?;
        for old in keys.iter().filter(|key| key.retired_at.is_none() && key.activates_at <= now) {
            if revokes_old_keys {
                if self.config.delete_verp_key(old.key_id).await? {
                    deleted.push(old.key_id);
                }
            } else if self.config.retire_verp_key(old.key_id, now).await? {
                retired.push(old.key_id);
            }
        }

        let message = format!(
            "bounce keys rotated at once by an operator: key {id} signs from now on; retired: {retired:?} (they still \
             verify what they signed); deleted: {deleted:?}. Other replicas load the change within 10 minutes"
        );
        self.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
        self.run_once().await?;
        Ok(BounceKeysRotated {
            key_id: id,
            signs_from: now,
            retired,
            deleted,
            other_replicas_by: now + RELOAD_INTERVAL,
        })
    }

    fn needs_new_key(&self, keys: &[VerpKey], now: OffsetDateTime) -> bool {
        let has_waiting_key = keys.iter().any(|key| key.retired_at.is_none() && key.activates_at > now);
        let (Some(period), Some(signing), false) = (self.period, signing_key(keys, now), has_waiting_key) else {
            return false;
        };
        now - signing.activates_at.max(signing.created_at) >= period
    }

    async fn add_key(&self, now: OffsetDateTime) -> Result<Vec<VerpKey>> {
        let owner = new_owner();
        if self.config.acquire_lease(LEASE_NAME, &owner, LEASE, now).await?.is_none() {
            return Ok(self.config.verp_keys().await?);
        }

        let result = self.add_key_under_lease(now).await;
        self.config.release_lease(LEASE_NAME, &owner).await?;
        result
    }

    async fn add_key_under_lease(&self, now: OffsetDateTime) -> Result<Vec<VerpKey>> {
        let keys = self.config.verp_keys().await?;
        let signing_id = match signing_key(&keys, now) {
            Some(signing) if self.needs_new_key(&keys, now) => signing.key_id,
            _ => return Ok(keys),
        };
        let held: Vec<u8> = keys.iter().map(|key| key.key_id).collect();
        let Some(id) = next_free_id(&held, signing_id) else {
            let message = format!(
                "no free bounce key id (all {MAX_KEYS} are in use); key {signing_id} keeps signing until a retired key \
                 expires"
            );
            self.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
            return Ok(keys);
        };
        let new_key = new_key(id, &*self.secrets, now, now + PENDING_PERIOD)?;
        self.config.add_verp_keys(&[new_key]).await?;
        self.inform(&format!("bounce key {id} created; it signs in an hour and replaces key {signing_id}"));
        Ok(self.config.verp_keys().await?)
    }

    fn load(&self, keys: &[VerpKey], signing: &VerpKey, loaded: &mut Option<String>) -> Result<()> {
        let mut fingerprint = signing.key_id.to_string();
        for key in keys {
            let _ = write!(fingerprint, ",{}@{}", key.key_id, key.created_at.unix_timestamp_nanos());
        }

        if loaded.as_ref() == Some(&fingerprint) {
            return Ok(());
        }

        let previous = self.ring.active_id();
        self.ring
            .replace(&opened(keys, &*self.secrets)?, signing.key_id)
            .map_err(|error| ServerError::new(error.to_string()).caused_by(error))?;
        *loaded = Some(fingerprint);
        if previous != signing.key_id {
            self.inform(&format!("bounce key {} signs from now on (was key {previous})", signing.key_id));
        }

        Ok(())
    }

    fn inform(&self, message: &str) {
        self.log.write(LogLevel::Information, LOG_SOURCE, message, None);
    }
}

fn new_owner() -> String {
    format!("{LEASE_NAME}-{}", ids::compact(ids::new_id()))
}

fn next_free_id(held: &[u8], signing_id: u8) -> Option<u8> {
    (1..MAX_KEYS).map(|step| (signing_id + step) % MAX_KEYS).find(|id| !held.contains(id))
}
