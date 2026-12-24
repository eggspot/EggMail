use std::sync::Arc;

use eggmail_core::{Clock, SecretProtector};
use eggmail_storage::{Storage, StorageEnvironment};
use eggmail_storage_portability::SwitchEndpoint;

use crate::error::{Result, ServerError};
use crate::secrets::key_ring::{SecretKeyRing, is_protected_at_rest};
use crate::secrets::key_wrapping::KeyWrapper;
use crate::settings::Settings;
use crate::settings::secrets::SecretsSettings;
use crate::startup::data_directory::DataDirectoryLock;

pub struct SwitchStore {
    endpoint: SwitchEndpoint,
    _lock: Option<DataDirectoryLock>,
}

impl SwitchStore {
    pub async fn open(
        settings: &Settings,
        lock: Option<DataDirectoryLock>,
        environment: StorageEnvironment,
    ) -> Result<Self> {
        let clock = Arc::clone(&environment.clock);
        let storage = Storage::open(settings.storage.clone(), environment).await?;
        Self::of_storage(storage, &settings.secrets, lock, &*clock).await
    }

    pub async fn of_storage(
        storage: Storage,
        settings: &SecretsSettings,
        lock: Option<DataDirectoryLock>,
        clock: &dyn Clock,
    ) -> Result<Self> {
        let ring = async {
            let wrapper = KeyWrapper::of_settings(settings).map_err(ServerError::new)?;
            let ring = SecretKeyRing::open(&storage.config, &wrapper, clock).await?;
            Ok((ring, are_keys_protected(settings, &storage).await?))
        };
        let ring: Result<(SecretKeyRing, bool)> = ring.await;
        match ring {
            Ok((ring, keys_protected_at_rest)) => {
                let secrets: Arc<dyn SecretProtector> = Arc::new(ring);
                let endpoint = SwitchEndpoint { storage: Arc::new(storage), secrets, keys_protected_at_rest };
                Ok(Self { endpoint, _lock: lock })
            }
            Err(error) => {
                storage.close().await;
                Err(error)
            }
        }
    }

    pub fn endpoint(&self) -> SwitchEndpoint {
        self.endpoint.clone()
    }

    pub async fn close(&self) {
        self.endpoint.storage.close().await;
    }
}

pub async fn are_keys_protected(secrets: &SecretsSettings, storage: &Storage) -> Result<bool> {
    let keys = storage.config.encryption_keys().await?;
    Ok(is_protected_at_rest(secrets.key_protection, &keys))
}
