use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use aws_lc_rs::rand;
use eggmail_core::clock::Clock;
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_objects::{KEY_LENGTH, ObjectSealer};
use eggmail_storage::records::ObjectEncryptionKey;
use eggmail_storage::stores::config::ConfigStore;
use time::OffsetDateTime;
use zeroize::Zeroizing;

use crate::creation_lease::find_or_create;
use crate::error::{Result, ServerError};

const FIRST_KEY_ID: i64 = 1;
const LEASE_NAME: &str = "object-encryption-key";
const LIFETIME_OF_A_KEY: Duration = Duration::from_hours(365 * 24);

struct Loaded {
    sealer: Arc<ObjectSealer>,
    newest_created_at: OffsetDateTime,
}

pub(super) struct ObjectKeys {
    config: ConfigStore,
    secrets: Arc<dyn SecretProtector>,
    clock: Arc<dyn Clock>,
    loaded: RwLock<Loaded>,
}

impl ObjectKeys {
    pub(super) async fn open(
        config: ConfigStore,
        secrets: Arc<dyn SecretProtector>,
        clock: Arc<dyn Clock>,
    ) -> Result<Self> {
        let find = async || {
            let stored = config.object_encryption_keys().await?;
            Ok((!stored.is_empty()).then_some(stored))
        };
        let create = async || Ok(vec![add_key(&config, &*secrets, &*clock, FIRST_KEY_ID).await?]);
        let stored = find_or_create(&config, &*clock, LEASE_NAME, find, create).await?;
        let loaded = RwLock::new(load(&stored, &*secrets)?);
        Ok(Self { config, secrets, clock, loaded })
    }

    pub(super) fn sealer(&self) -> Arc<ObjectSealer> {
        Arc::clone(&self.loaded.read().unwrap_or_else(PoisonError::into_inner).sealer)
    }

    pub(super) async fn reload(&self) -> Result<Arc<ObjectSealer>> {
        let loaded = load(&self.config.object_encryption_keys().await?, &*self.secrets)?;
        let sealer = Arc::clone(&loaded.sealer);
        *self.loaded.write().unwrap_or_else(PoisonError::into_inner) = loaded;
        Ok(sealer)
    }

    pub(super) async fn replace_when_old(&self) -> Result<bool> {
        if !self.is_newest_old() {
            return Ok(false);
        }

        let newest = self.reload().await?.newest_key();
        if !self.is_newest_old() {
            return Ok(false);
        }

        add_key(&self.config, &*self.secrets, &*self.clock, newest + 1).await?;
        self.reload().await?;
        Ok(true)
    }

    fn is_newest_old(&self) -> bool {
        let newest = self.loaded.read().unwrap_or_else(PoisonError::into_inner).newest_created_at;
        newest + LIFETIME_OF_A_KEY <= self.clock.now()
    }
}

async fn add_key(
    config: &ConfigStore,
    secrets: &dyn SecretProtector,
    clock: &dyn Clock,
    key_id: i64,
) -> Result<ObjectEncryptionKey> {
    let mut key = Zeroizing::new([0; KEY_LENGTH]);
    rand::fill(key.as_mut_slice())
        .map_err(|_| ServerError::new("The operating system provides no random bytes."))?;
    let key_protected = secrets.protect(key.as_slice(), SecretPurpose::ObjectEncryptionKey)?;
    let stored = ObjectEncryptionKey { key_id, key_protected, created_at: clock.now() };
    config.add_object_encryption_key(&stored).await?;
    Ok(stored)
}

fn load(stored: &[ObjectEncryptionKey], secrets: &dyn SecretProtector) -> Result<Loaded> {
    let unusable = || ServerError::new("The keys that encrypt the object storage cannot be read.");
    let newest_created_at = stored.last().ok_or_else(unusable)?.created_at;
    let mut keys = Vec::with_capacity(stored.len());
    for key in stored {
        let plain = secrets.unprotect(&key.key_protected, SecretPurpose::ObjectEncryptionKey);
        keys.push((key.key_id, Zeroizing::new(plain.map_err(|error| unusable().caused_by(error))?)));
    }

    let sealer = ObjectSealer::new(keys.iter().map(|(id, key)| (*id, key.as_slice()))).ok_or_else(unusable)?;
    Ok(Loaded { sealer: Arc::new(sealer), newest_created_at })
}
