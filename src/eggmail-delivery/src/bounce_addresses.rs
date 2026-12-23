mod cache;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::{EmailAddress, LogLevel};
use eggmail_dsn::BounceTokens;
use eggmail_policy::ReturnPath;
use eggmail_storage::Result;
use eggmail_storage::records::{ClaimedDelivery, MessageSource};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::services::DeliveryServices;
use cache::{AddressKey, BounceAddressCache};

const MAX_ADDRESS_LENGTH: usize = 254;
const RETURN_PATH_REMEMBERED_FOR: Duration = Duration::from_secs(60);
const MAX_REMEMBERED_RETURN_PATHS: usize = 4096;

#[derive(Clone)]
struct DomainReturnPath {
    domain_id: Uuid,
    host: Option<Arc<str>>,
    expires_at: Duration,
}

pub(crate) struct BounceAddresses {
    services: DeliveryServices,
    tokens: BounceTokens,
    shared_domain: Arc<str>,
    return_paths: Mutex<HashMap<String, DomainReturnPath>>,
    addresses: BounceAddressCache,
}

impl BounceAddresses {
    pub(crate) fn new(services: DeliveryServices, bounce_domain: Option<&str>) -> Option<Self> {
        let shared_domain = bounce_domain.map(str::trim).filter(|domain| !domain.is_empty())?;
        let tokens = services.bounce_tokens.clone()?;
        Some(Self {
            services,
            tokens,
            shared_domain: Arc::from(ReturnPath::select(None, shared_domain).host),
            return_paths: Mutex::default(),
            addresses: BounceAddressCache::default(),
        })
    }

    pub(crate) async fn sender_for(&self, delivery: &ClaimedDelivery, now: OffsetDateTime) -> Result<EmailAddress> {
        let keeps_its_sender =
            matches!(delivery.source, MessageSource::Bounce | MessageSource::Forward | MessageSource::Gateway);
        if delivery.envelope_from.is_null() || keeps_its_sender {
            return Ok(delivery.envelope_from.clone());
        }

        let (domain_id, Some(host)) = self.return_path_of(delivery.sending_domain.as_deref()).await? else {
            return Ok(delivery.envelope_from.clone());
        };
        let key = AddressKey {
            key_id: self.tokens.active_key_id(),
            tenant_id: delivery.tenant_id,
            domain_id,
            host: Arc::clone(&host),
            destination: delivery.recipient_domain.clone(),
            hour: BounceTokens::hour_stamp(now),
        };
        let destination = Some(delivery.recipient_domain.as_str());
        let bounce_address = self.addresses.get_or_create(key, || {
            let address = self.tokens.address(delivery.tenant_id, domain_id, &host, now, destination);
            EmailAddress::parse(&address, true).ok()
        });
        Ok(bounce_address.unwrap_or_else(|| delivery.envelope_from.clone()))
    }

    async fn return_path_of(&self, sending_domain: Option<&str>) -> Result<(Uuid, Option<Arc<str>>)> {
        let Some(name) = sending_domain.filter(|name| !name.is_empty()).map(str::to_ascii_lowercase) else {
            return Ok((Uuid::nil(), Some(Arc::clone(&self.shared_domain))));
        };

        let now = self.services.clock.monotonic();
        if let Some(known) = self.lock().get(&name).filter(|known| now < known.expires_at) {
            return Ok((known.domain_id, known.host.clone()));
        }

        let config = &self.services.storage.config;
        let domain = config.find_domain(&name).await?;
        let sends_through_a_gateway = match &domain {
            Some(domain) => config.gateway_connection_of_domain(domain.id).await?.is_some(),
            None => false,
        };
        let host = (!sends_through_a_gateway)
            .then(|| self.usable_host(&name, ReturnPath::select(domain.as_ref(), &self.shared_domain)));
        let found = DomainReturnPath {
            domain_id: domain.map_or(Uuid::nil(), |domain| domain.id),
            host,
            expires_at: now + RETURN_PATH_REMEMBERED_FOR,
        };
        let mut return_paths = self.lock();
        if return_paths.len() >= MAX_REMEMBERED_RETURN_PATHS {
            return_paths.retain(|_, known| now < known.expires_at);
        }

        return_paths.insert(name, found.clone());
        Ok((found.domain_id, found.host))
    }

    fn usable_host(&self, sending_domain: &str, return_path: ReturnPath) -> Arc<str> {
        let ReturnPath { host, is_dedicated } = return_path;
        if !is_dedicated {
            return Arc::clone(&self.shared_domain);
        }

        if BounceTokens::max_address_length(&host) <= MAX_ADDRESS_LENGTH {
            return Arc::from(host);
        }

        let warning = format!(
            "the return-path host {host} is too long for a bounce address; mail of {sending_domain} uses the shared \
            bounce domain"
        );
        self.services.log(LogLevel::Warning, &warning, None);
        Arc::clone(&self.shared_domain)
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<String, DomainReturnPath>> {
        self.return_paths.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
