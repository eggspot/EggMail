use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::{Clock, SecretProtector, SecretPurpose};
use eggmail_dkim::{DkimSigner, SignerOptions, SigningKey};
use eggmail_storage::records::DkimKey;
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

type Cause = Arc<dyn Error + Send + Sync>;
type Lookup = Result<Option<Arc<DkimSigner>>, DkimKeyUnavailable>;

#[derive(Debug, Clone)]
pub struct DkimKeyUnavailable {
    pub domain: String,
    pub key_id: Option<Uuid>,
    pub was_known: bool,
    cause: Cause,
}

impl DkimKeyUnavailable {
    fn new(domain: &str, key_id: Option<Uuid>, cause: impl Error + Send + Sync + 'static) -> Self {
        Self { domain: domain.to_owned(), key_id, was_known: false, cause: Arc::new(cause) }
    }
}

impl fmt::Display for DkimKeyUnavailable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { domain, cause, .. } = self;
        match self.key_id {
            Some(key_id) => write!(f, "DKIM key {} of {domain} cannot be read: {cause}", key_id.simple()),
            None => write!(f, "DKIM key of {domain} cannot be read: {cause}"),
        }
    }
}

impl Error for DkimKeyUnavailable {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        Some(self.cause.as_ref())
    }
}

struct CachedLookup {
    lookup: Lookup,
    expires_at: Duration,
}

#[derive(Default)]
struct Cache {
    lookups: HashMap<String, CachedLookup>,
    signers: HashMap<Uuid, Arc<DkimSigner>>,
}

pub struct DkimSigners {
    config: ConfigStore,
    secrets: Arc<dyn SecretProtector>,
    clock: Arc<dyn Clock>,
    remembered_for: Duration,
    cache: Mutex<Cache>,
}

impl DkimSigners {
    pub const DEFAULT_REMEMBERED_FOR: Duration = Duration::from_secs(60);

    pub fn new(
        config: ConfigStore,
        secrets: Arc<dyn SecretProtector>,
        clock: Arc<dyn Clock>,
        remembered_for: Duration,
    ) -> Self {
        Self { config, secrets, clock, remembered_for, cache: Mutex::default() }
    }

    pub async fn signer_for(&self, sending_domain: &str) -> Lookup {
        let name = sending_domain.trim().trim_end_matches('.').to_ascii_lowercase();
        if name.is_empty() {
            return Ok(None);
        }

        let now = self.clock.monotonic();
        if let Some(known) = self.known(&name, now) {
            return known;
        }

        let lookup = self.load(&name).await;
        let cached = CachedLookup { lookup: lookup.clone(), expires_at: now + self.remembered_for };
        self.lock().lookups.insert(name, cached);
        lookup
    }

    fn known(&self, name: &str, now: Duration) -> Option<Lookup> {
        let cache = self.lock();
        let cached = cache.lookups.get(name).filter(|cached| now < cached.expires_at)?;
        let lookup = cached.lookup.clone();
        Some(lookup.map_err(|failure| DkimKeyUnavailable { was_known: true, ..failure }))
    }

    async fn load(&self, name: &str) -> Lookup {
        let unreadable = |error| DkimKeyUnavailable::new(name, None, error);
        let mut candidate = name;
        loop {
            if let Some(domain) = self.config.find_domain(candidate).await.map_err(unreadable)? {
                let keys = self.config.dkim_keys(domain.id).await.map_err(unreadable)?;
                let usable = keys.iter().filter(|key| key.active && key.retired_at.is_none());
                let newest = usable.max_by_key(|key| key.created_at);
                return newest.map(|key| self.signer_of(&domain.name, key)).transpose();
            }

            match candidate.split_once('.') {
                Some((_, parent)) if parent.contains('.') => candidate = parent,
                _ => return Ok(None),
            }
        }
    }

    fn signer_of(&self, domain: &str, key: &DkimKey) -> Result<Arc<DkimSigner>, DkimKeyUnavailable> {
        if let Some(signer) = self.lock().signers.get(&key.id) {
            return Ok(Arc::clone(signer));
        }

        let encoded = self
            .secrets
            .unprotect(&key.private_key_protected, SecretPurpose::DkimKey)
            .map_err(|error| DkimKeyUnavailable::new(domain, Some(key.id), error))?;
        let signer = SigningKey::from_der(&encoded)
            .and_then(|private| {
                DkimSigner::new(SignerOptions::new(domain, &key.selector), private, Arc::clone(&self.clock))
            })
            .map(Arc::new)
            .map_err(|error| DkimKeyUnavailable::new(domain, Some(key.id), error))?;
        self.lock().signers.insert(key.id, Arc::clone(&signer));
        Ok(signer)
    }

    fn lock(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
