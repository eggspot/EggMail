use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use eggmail_core::clock::Clock;
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_http_client::{HttpClient, Reach};
use eggmail_storage::records::IdentityProvider;
use eggmail_storage::stores::config::ConfigStore;
use time::OffsetDateTime;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::{CompanyProvider, OidcClient};
use crate::error::{Result, ServerError};
use crate::webhook_networks::WebhookNetworks;

const MOST_KEPT: usize = 1000;

pub struct CompanyProviderServices {
    pub config: ConfigStore,
    pub secrets: Arc<dyn SecretProtector>,
    pub http: HttpClient,
    pub networks: Arc<WebhookNetworks>,
    pub clock: Arc<dyn Clock>,
    pub origin: Option<String>,
}

struct Kept {
    changed_at: OffsetDateTime,
    client: Arc<OidcClient>,
}

pub struct CompanyProviders {
    services: CompanyProviderServices,
    kept: Mutex<HashMap<Uuid, Kept>>,
}

impl CompanyProviders {
    pub fn new(services: CompanyProviderServices) -> Self {
        Self { services, kept: Mutex::default() }
    }

    pub fn origin(&self) -> Option<&str> {
        self.services.origin.as_deref()
    }

    pub async fn client_of(&self, tenant_id: Uuid) -> Result<Option<Arc<OidcClient>>> {
        let provider = self.services.config.identity_provider(tenant_id).await?;
        let Some(provider) = provider.filter(|provider| provider.enabled) else {
            return Ok(None);
        };
        if let Some(client) = self.kept_client(tenant_id, provider.changed_at) {
            return Ok(Some(client));
        }

        let changed_at = provider.changed_at;
        let Some(client) = self.connect(provider).await?.map(Arc::new) else {
            return Ok(None);
        };
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if kept.len() >= MOST_KEPT {
            kept.clear();
        }

        kept.insert(tenant_id, Kept { changed_at, client: Arc::clone(&client) });
        Ok(Some(client))
    }

    fn kept_client(&self, tenant_id: Uuid, changed_at: OffsetDateTime) -> Option<Arc<OidcClient>> {
        let kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        kept.get(&tenant_id).filter(|kept| kept.changed_at == changed_at).map(|kept| Arc::clone(&kept.client))
    }

    pub async fn connect(&self, provider: IdentityProvider) -> Result<Option<OidcClient>> {
        let Some(origin) = self.services.origin.clone() else {
            return Ok(None);
        };
        let client_secret = match &provider.client_secret_protected {
            Some(protected) => {
                let secret = self.services.secrets.unprotect(protected, SecretPurpose::IdentityProvider)?;
                let secret = String::from_utf8(secret).map_err(ServerError::of)?;
                Some(Zeroizing::new(secret))
            }
            None => None,
        };
        let networks = self.services.networks.load(provider.tenant_id).await?;
        let company = CompanyProvider {
            tenant_id: provider.tenant_id,
            name: provider.name,
            issuer: provider.issuer,
            client_id: provider.client_id,
            client_secret,
            origin,
            reach: Reach::public_and(networks),
        };
        Ok(Some(OidcClient::of_company(company, self.services.http.clone(), Arc::clone(&self.services.clock))))
    }
}
