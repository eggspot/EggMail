use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::{BoxFuture, IpNetwork};
use eggmail_storage::StorageError;
use eggmail_storage::stores::config::ConfigStore;
use eggmail_webhooks::AllowedNetworks;
use uuid::Uuid;

use crate::change_signal::ChangeSignal;
use crate::settings::stored::scalar;
use crate::tenant_cache::TenantCache;

pub const SETTING_KEY: &str = "Webhooks:AllowedNetworks";
const LIFETIME: Duration = Duration::from_secs(30);

pub struct WebhookNetworks {
    config: ConfigStore,
    networks: TenantCache<Arc<[IpNetwork]>>,
    changes: Arc<ChangeSignal>,
}

impl WebhookNetworks {
    pub fn new(config: ConfigStore, clock: Arc<dyn Clock>) -> Self {
        let changes = Arc::new(ChangeSignal::default());
        Self { config, networks: TenantCache::new(LIFETIME, clock, Arc::clone(&changes)), changes }
    }

    pub async fn load(&self, tenant_id: Uuid) -> Result<Arc<[IpNetwork]>, StorageError> {
        self.networks.get_or_load(tenant_id, self.stored(tenant_id)).await
    }

    pub fn note_change(&self) {
        self.changes.note();
    }

    async fn stored(&self, tenant_id: Uuid) -> Result<Arc<[IpNetwork]>, StorageError> {
        let settings = self.config.settings(Some(tenant_id)).await?;
        let stored = settings.iter().find(|setting| setting.key.eq_ignore_ascii_case(SETTING_KEY));
        let text = stored.and_then(|setting| scalar(&setting.value_json)).unwrap_or_default();
        Ok(parse(&text).unwrap_or_default().into())
    }
}

impl AllowedNetworks for WebhookNetworks {
    fn of_tenant(&self, tenant_id: Uuid) -> BoxFuture<'_, Arc<[IpNetwork]>> {
        Box::pin(async move { self.load(tenant_id).await.unwrap_or_default() })
    }
}

pub fn parse(text: &str) -> Result<Vec<IpNetwork>, String> {
    let parts = text.split([',', ';', ' ', '\n']).map(str::trim).filter(|part| !part.is_empty());
    let to_network = |part: &str| {
        part.parse().map_err(|_| format!("'{part}' is not a network in CIDR form (for example 10.0.0.0/8)."))
    };
    parts.map(to_network).collect()
}
