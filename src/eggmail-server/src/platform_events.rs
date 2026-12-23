use std::sync::Arc;

use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::Storage;
use eggmail_storage::records::{Domain, DomainStatus, Tenant, WebhookEventDraft};
use eggmail_storage::stores::config::ConfigStore;
use eggmail_storage::stores::webhooks::WebhookOutbox;
use eggmail_webhooks::events;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::error::Result;

const LOG_SOURCE: &str = "platform";

#[derive(Clone)]
pub struct PlatformEvents {
    config: ConfigStore,
    outbox: WebhookOutbox,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    is_enabled: bool,
}

impl PlatformEvents {
    pub fn new(storage: &Storage, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>, is_enabled: bool) -> Self {
        Self { config: storage.config.clone(), outbox: storage.webhooks.clone(), clock, log, is_enabled }
    }

    pub fn is_enabled(&self) -> bool {
        self.is_enabled
    }

    pub async fn domain_status_changed(&self, domain: &Domain, previous: DomainStatus) {
        let draft = |tenant: &Tenant, at| events::domain_status_changed(tenant, domain, previous, at);
        self.raise(domain.tenant_id, draft).await;
    }

    pub async fn raise(&self, tenant_id: Uuid, draft: impl FnOnce(&Tenant, OffsetDateTime) -> WebhookEventDraft) {
        if !self.is_enabled {
            return;
        }

        if let Err(error) = self.enqueue(tenant_id, draft).await {
            let message = format!("an event about tenant {} could not be queued", ids::compact(tenant_id));
            self.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
        }
    }

    async fn enqueue(
        &self,
        tenant_id: Uuid,
        draft: impl FnOnce(&Tenant, OffsetDateTime) -> WebhookEventDraft,
    ) -> Result<()> {
        if let Some(tenant) = self.config.tenant(tenant_id).await? {
            let now = self.clock.now();
            self.outbox.enqueue_for_platform(tenant_id, &draft(&tenant, now), now).await?;
        }

        Ok(())
    }
}
