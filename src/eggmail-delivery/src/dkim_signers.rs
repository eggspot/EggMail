use std::collections::HashMap;
use std::error::Error;
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::{Clock, SecretProtector, SecretPurpose};
use eggmail_dkim::{CompanionKey, DkimError, DkimSigner, SignerOptions, SigningKey, dns_record};
use eggmail_storage::records::{DkimKey, DomainRecordCheck};
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

const PUBLISHED: &str = "ok";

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
    signers: HashMap<(Uuid, bool), Arc<DkimSigner>>,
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
                let Some(newest) = newest else {
                    return Ok(None);
                };
                let checks = self.config.domain_record_checks(domain.id).await.map_err(unreadable)?;
                let has_companion = is_companion_published(&domain.name, newest, &checks);
                return self.signer_of(&domain.name, newest, has_companion).map(Some);
            }

            match candidate.split_once('.') {
                Some((_, parent)) if parent.contains('.') => candidate = parent,
                _ => return Ok(None),
            }
        }
    }

    fn signer_of(
        &self,
        domain: &str,
        key: &DkimKey,
        has_companion: bool,
    ) -> Result<Arc<DkimSigner>, DkimKeyUnavailable> {
        if let Some(signer) = self.lock().signers.get(&(key.id, has_companion)) {
            return Ok(Arc::clone(signer));
        }

        let encoded = self
            .secrets
            .unprotect(&key.private_key_protected, SecretPurpose::DkimKey)
            .map_err(|error| DkimKeyUnavailable::new(domain, Some(key.id), error))?;
        let signer = SigningKey::from_der(&encoded)
            .and_then(|private| self.signer_with(domain, &key.selector, private, has_companion))
            .map(Arc::new)
            .map_err(|error| DkimKeyUnavailable::new(domain, Some(key.id), error))?;
        self.lock().signers.insert((key.id, has_companion), Arc::clone(&signer));
        Ok(signer)
    }

    fn signer_with(
        &self,
        domain: &str,
        selector: &str,
        key: SigningKey,
        has_companion: bool,
    ) -> Result<DkimSigner, DkimError> {
        let companion = has_companion.then(|| CompanionKey::of(&key)).transpose()?;
        let signer = DkimSigner::new(SignerOptions::new(domain, selector), key, Arc::clone(&self.clock))?;
        let Some(companion) = companion else {
            return Ok(signer);
        };
        let options = SignerOptions::new(domain, &dns_record::companion_selector(selector));
        Ok(signer.together_with(DkimSigner::of_companion(options, companion, Arc::clone(&self.clock))?))
    }

    fn lock(&self) -> MutexGuard<'_, Cache> {
        self.cache.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn is_companion_published(domain: &str, key: &DkimKey, checks: &[DomainRecordCheck]) -> bool {
    let host = dns_record::name(domain, &dns_record::companion_selector(&key.selector)).to_lowercase();
    let record_key = format!("TXT|{host}");
    checks.iter().any(|check| check.record_key == record_key && check.status == PUBLISHED)
}
