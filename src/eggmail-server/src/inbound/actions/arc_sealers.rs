use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_auth::arc::{ArcSealer, ArcSealerOptions};
use eggmail_core::clock::Clock;
use eggmail_core::{SecretProtector, SecretPurpose};
use eggmail_dkim::SigningKey;
use eggmail_storage::stores::config::ConfigStore;
use uuid::Uuid;

use crate::error::{Result, ServerError};

const REMEMBERED_FOR: Duration = Duration::from_mins(1);

pub struct ArcSealers {
    config: ConfigStore,
    secrets: Arc<dyn SecretProtector>,
    clock: Arc<dyn Clock>,
    known: Mutex<HashMap<(Uuid, String), KnownSealer>>,
}

struct KnownSealer {
    sealer: Option<Arc<ArcSealer>>,
    loaded_at: Duration,
}

impl ArcSealers {
    pub fn new(config: ConfigStore, secrets: Arc<dyn SecretProtector>, clock: Arc<dyn Clock>) -> Self {
        Self { config, secrets, clock, known: Mutex::default() }
    }

    pub async fn sealer_for(&self, tenant_id: Uuid, domain: &str) -> Result<Option<Arc<ArcSealer>>> {
        let name = domain.trim().trim_end_matches('.').to_lowercase();
        let key = (tenant_id, name);
        if let Some(sealer) = self.known_sealer(&key) {
            return Ok(sealer);
        }

        let loaded_at = self.clock.monotonic();
        let sealer = self.load(tenant_id, &key.1).await?;
        self.lock().insert(key, KnownSealer { sealer: sealer.clone(), loaded_at });
        Ok(sealer)
    }

    fn known_sealer(&self, key: &(Uuid, String)) -> Option<Option<Arc<ArcSealer>>> {
        let known = self.lock();
        let known = known.get(key).filter(|known| self.clock.elapsed_since(known.loaded_at) < REMEMBERED_FOR)?;
        Some(known.sealer.clone())
    }

    async fn load(&self, tenant_id: Uuid, name: &str) -> Result<Option<Arc<ArcSealer>>> {
        let domain = self.config.find_domain(name).await?;
        let Some(domain) = domain.filter(|domain| domain.tenant_id == tenant_id) else {
            return Ok(None);
        };
        let keys = self.config.dkim_keys(domain.id).await?;
        let usable = keys.iter().filter(|key| key.active && key.retired_at.is_none());
        let Some(key) = usable.max_by_key(|key| key.created_at) else {
            return Ok(None);
        };
        let encoded = self.secrets.unprotect(&key.private_key_protected, SecretPurpose::DkimKey)?;
        let options = ArcSealerOptions::new(&domain.name, &key.selector);
        let sealer = SigningKey::from_der(&encoded)
            .and_then(|private| ArcSealer::new(options, private, Arc::clone(&self.clock)))
            .map_err(|error| ServerError::new("the DKIM key cannot be used").caused_by(error))?;
        Ok(Some(Arc::new(sealer)))
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<(Uuid, String), KnownSealer>> {
        self.known.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
