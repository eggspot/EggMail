pub mod cache;
pub mod health;
mod keys;
pub mod metrics;
pub mod ownership;
pub mod upkeep;

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::{SecretProtector, ids};
use eggmail_http_client::HttpClient;
use eggmail_objects::{Bucket, BucketOptions, ObjectPage, ObjectStorageError, RequestSigner, UnreadableObject};
use eggmail_observability::metric_catalog::{ObservedMetric, single};
use eggmail_storage::records::BodyKind;
use eggmail_storage::stores::config::ConfigStore;
use tokio::time::timeout;
use uuid::Uuid;

use self::cache::ObjectCache;
use self::keys::ObjectKeys;
use self::ownership::{BucketOwner, installation_id, owner_of};
use crate::error::{Result, ServerError};
use crate::settings::object_storage::ObjectStorageSettings;
use crate::stored_bodies::BodyUnavailable;

const LOG_SOURCE: &str = "object storage";
const CACHE_DIRECTORY: &str = "object-cache";
const MAX_OBJECT_BYTES: usize = 256 * 1024 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const LONGEST_WAIT_OF_A_SENDER: Duration = Duration::from_secs(5);
const PAUSE_AFTER_A_FAILED_WRITE: Duration = Duration::from_secs(30);
const BETWEEN_CHECKS: Duration = Duration::from_mins(1);
const BETWEEN_CHECKS_OF_A_BROKEN_STORAGE: Duration = Duration::from_secs(15);

pub struct ObjectStorageServices {
    pub http: HttpClient,
    pub config: ConfigStore,
    pub secrets: Arc<dyn SecretProtector>,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub data_directory: PathBuf,
}

struct FailedWrite {
    problem: String,
    failed_at: Duration,
}

#[derive(Default)]
struct Standing {
    owner: Option<BucketOwner>,
    checked_at: Option<Duration>,
    failed_check: Option<String>,
    failed_write: Option<FailedWrite>,
}

impl Standing {
    fn problem(&self) -> Option<String> {
        let failed_write = self.failed_write.as_ref().map(|failed| failed.problem.clone());
        self.failed_check.clone().or(failed_write)
    }
}

pub struct ObjectStorage {
    bucket: Bucket,
    prefix: String,
    installation_id: String,
    keys: ObjectKeys,
    cache: Option<ObjectCache>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    standing: Mutex<Standing>,
}

impl ObjectStorage {
    pub async fn open(settings: &ObjectStorageSettings, services: ObjectStorageServices) -> Result<Option<Self>> {
        if !settings.is_enabled() {
            return Ok(None);
        }

        let ObjectStorageServices { http, config, secrets, clock, log, data_directory } = services;
        let endpoint = settings
            .endpoint_url()
            .ok_or_else(|| ServerError::new("ObjectStorage:Endpoint is not the address of an object storage."))?;
        let options = BucketOptions {
            endpoint,
            name: settings.bucket.clone().unwrap_or_default(),
            has_name_in_path: settings.has_bucket_in_path,
            request_timeout: REQUEST_TIMEOUT,
        };
        let signer = RequestSigner::new(settings.credentials().map_err(ServerError::new)?, settings.region.clone());
        let bucket = Bucket::new(http, signer, Arc::clone(&clock), &options).map_err(ServerError::of)?;
        let installation_id = installation_id(&config, &*clock).await?;
        let keys = ObjectKeys::open(config, secrets, Arc::clone(&clock)).await?;
        let cache = open_cache(data_directory.join(CACHE_DIRECTORY), settings.cache_bytes, &*log).await;
        Ok(Some(Self {
            bucket,
            prefix: settings.prefix.clone(),
            installation_id,
            keys,
            cache,
            clock,
            log,
            standing: Mutex::default(),
        }))
    }

    pub fn metric(self: &Arc<Self>) -> ObservedMetric {
        let objects = Arc::clone(self);
        ObservedMetric::gauge(metrics::CACHE_SIZE, move || {
            objects.cache.as_ref().map(|cache| single(cache.size())).unwrap_or_default()
        })
    }

    pub fn problem(&self) -> Option<String> {
        self.standing().problem()
    }

    pub fn belongs_to_another_installation(&self) -> bool {
        self.standing().owner == Some(BucketOwner::AnotherInstallation)
    }

    pub fn takes_objects(&self) -> bool {
        let standing = self.standing();
        let is_pausing = standing
            .failed_write
            .as_ref()
            .is_some_and(|failed| self.clock.elapsed_since(failed.failed_at) < PAUSE_AFTER_A_FAILED_WRITE);
        standing.owner == Some(BucketOwner::ThisInstallation) && standing.failed_check.is_none() && !is_pausing
    }

    pub async fn check_when_due(&self) {
        {
            let standing = self.standing();
            let works = standing.owner.is_some() && standing.failed_check.is_none();
            let pause = if works { BETWEEN_CHECKS } else { BETWEEN_CHECKS_OF_A_BROKEN_STORAGE };
            if standing.checked_at.is_some_and(|at| self.clock.elapsed_since(at) < pause) {
                return;
            }
        }

        let owner = owner_of(&self.bucket, &self.prefix, &self.installation_id).await;
        let checked_at = self.clock.monotonic();
        self.update(|standing| {
            standing.checked_at = Some(checked_at);
            match owner {
                Ok(owner) => {
                    standing.owner = Some(owner);
                    standing.failed_check = None;
                }
                Err(error) => standing.failed_check = Some(error.to_string()),
            }
        });
    }

    pub async fn store(&self, kind: BodyKind, tenant_id: Uuid, content: &[u8]) -> Result<String, ObjectStorageError> {
        let object_key = self.new_key(kind, tenant_id);
        let sealed = Bytes::from(self.keys.sealer().seal(&object_key, content));
        self.noted(self.bucket.put(&object_key, sealed.clone()).await)?;
        if kind == BodyKind::Mail
            && let Some(cache) = &self.cache
        {
            cache.put(&object_key, sealed).await;
        }

        Ok(object_key)
    }

    pub async fn store_in_time(&self, kind: BodyKind, tenant_id: Uuid, content: &[u8]) -> Option<String> {
        if self.takes_objects() {
            match timeout(LONGEST_WAIT_OF_A_SENDER, self.store(kind, tenant_id, content)).await {
                Ok(Ok(object_key)) => return Some(object_key),
                Ok(Err(_)) => {}
                Err(_) => self.note_failed_write(&ObjectStorageError::TimedOut),
            }
        }

        metrics::KEPT_IN_DATABASE.add(1);
        None
    }

    pub async fn read(&self, object_key: &str) -> Result<Bytes, BodyUnavailable> {
        if let Some(cache) = &self.cache {
            let sealed = cache.get(object_key).await;
            let content = sealed.and_then(|sealed| self.keys.sealer().open(object_key, &sealed).ok());
            metrics::CACHE_READS.add_for(&[if content.is_some() { "hit" } else { "miss" }], 1);
            if let Some(content) = content {
                return Ok(content);
            }
        }

        let sealed = match self.bucket.get(object_key, MAX_OBJECT_BYTES).await {
            Ok(Some(sealed)) => sealed,
            Ok(None) => {
                self.warn(&format!("the object {object_key} is missing"), None);
                return Err(BodyUnavailable::Missing);
            }
            Err(error) => {
                self.warn(&format!("the object {object_key} could not be read"), Some(&error));
                return Err(BodyUnavailable::Unreachable);
            }
        };
        let content = self.opened(object_key, &sealed).await?;
        if let Some(cache) = &self.cache {
            cache.put(object_key, sealed).await;
        }

        Ok(content)
    }

    pub async fn delete(&self, object_key: &str) -> Result<(), ObjectStorageError> {
        self.noted(self.bucket.delete(object_key).await)?;
        if let Some(cache) = &self.cache {
            cache.remove(object_key).await;
        }

        Ok(())
    }

    pub async fn list(&self, kind: BodyKind, next: Option<&str>) -> Result<ObjectPage, ObjectStorageError> {
        self.bucket.list(&self.prefix_of(kind), next).await
    }

    pub async fn replace_key_when_old(&self) -> Result<()> {
        if self.keys.replace_when_old().await? {
            self.log.write(LogLevel::Information, LOG_SOURCE, "new objects are encrypted with a new key", None);
        }

        Ok(())
    }

    async fn opened(&self, object_key: &str, sealed: &[u8]) -> Result<Bytes, BodyUnavailable> {
        let mut opened = self.keys.sealer().open(object_key, sealed);
        if matches!(opened, Err(UnreadableObject::UnknownKey(_))) {
            opened = match self.keys.reload().await {
                Ok(sealer) => sealer.open(object_key, sealed),
                Err(error) => {
                    self.warn("the keys of the object storage could not be read", Some(&error));
                    return Err(BodyUnavailable::Unreachable);
                }
            };
        }

        opened.map_err(|error| {
            let message = format!("the object {object_key} cannot be opened");
            self.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
            BodyUnavailable::Missing
        })
    }

    fn prefix_of(&self, kind: BodyKind) -> String {
        format!("{}{}/", self.prefix, kind.name())
    }

    fn new_key(&self, kind: BodyKind, tenant_id: Uuid) -> String {
        let now = self.clock.now();
        format!(
            "{}{}/{}/{:02}/{}",
            self.prefix_of(kind),
            ids::compact(tenant_id),
            now.year(),
            u8::from(now.month()),
            ids::compact(ids::new_id())
        )
    }

    fn noted<T>(&self, result: Result<T, ObjectStorageError>) -> Result<T, ObjectStorageError> {
        match &result {
            Ok(_) => self.update(|standing| standing.failed_write = None),
            Err(error) => self.note_failed_write(error),
        }

        result
    }

    fn note_failed_write(&self, error: &ObjectStorageError) {
        let failed = FailedWrite { problem: error.to_string(), failed_at: self.clock.monotonic() };
        self.update(|standing| standing.failed_write = Some(failed));
    }

    fn update(&self, change: impl FnOnce(&mut Standing)) {
        let (before, after, was_foreign) = {
            let mut standing = self.standing();
            let was_foreign = standing.owner == Some(BucketOwner::AnotherInstallation);
            let before = standing.problem();
            change(&mut standing);
            (before, standing.problem(), was_foreign)
        };
        match (before, after) {
            (None, Some(problem)) => self.warn(&format!("message bodies stay in the database: {problem}"), None),
            (Some(_), None) => self.log.write(LogLevel::Information, LOG_SOURCE, "it works again", None),
            _ => {}
        }

        if !was_foreign && self.belongs_to_another_installation() {
            self.warn("the bucket belongs to another installation; nothing is written to it", None);
        }
    }

    fn warn(&self, message: &str, error: Option<&(dyn std::error::Error + 'static)>) {
        self.log.write(LogLevel::Warning, LOG_SOURCE, message, error);
    }

    fn standing(&self) -> MutexGuard<'_, Standing> {
        self.standing.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

async fn open_cache(directory: PathBuf, max_bytes: u64, log: &dyn MtaLog) -> Option<ObjectCache> {
    if max_bytes == 0 {
        return None;
    }

    let opened = tokio::task::spawn_blocking(move || ObjectCache::open(directory, max_bytes)).await.ok()?;
    let no_cache = "there is no disk cache of message bodies: its folder cannot be used";
    opened.inspect_err(|error| log.write(LogLevel::Warning, LOG_SOURCE, no_cache, Some(error))).ok()
}
