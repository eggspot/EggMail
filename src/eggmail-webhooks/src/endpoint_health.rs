use std::sync::Arc;
use std::time::Duration;

use eggmail_core::timestamps::iso_milliseconds;
use eggmail_core::{LogLevel, MtaLog};
use eggmail_storage::Result;
use eggmail_storage::records::WebhookEndpoint;
use eggmail_storage::stores::config::ConfigStore;
use eggmail_storage::stores::webhooks::WebhookOutbox;
use time::OffsetDateTime;

use crate::{events, metrics};

pub struct EndpointHealth {
    config: ConfigStore,
    outbox: WebhookOutbox,
    disable_after: Duration,
    log: Arc<dyn MtaLog>,
}

impl EndpointHealth {
    pub fn new(config: ConfigStore, outbox: WebhookOutbox, disable_after: Duration, log: Arc<dyn MtaLog>) -> Self {
        Self { config, outbox, disable_after, log }
    }

    pub async fn record_success(&self, endpoint: &WebhookEndpoint) -> Result<()> {
        if endpoint.failing_since.is_none() {
            return Ok(());
        }

        self.config.end_webhook_endpoint_failure(endpoint.id).await
    }

    pub async fn record_failure(&self, endpoint: &WebhookEndpoint, at: OffsetDateTime) -> Result<()> {
        match self.config.note_webhook_endpoint_failure(endpoint.id, at).await? {
            Some(since) if at - since >= self.disable_after => {
                self.disable(endpoint, &format!("Failing continuously since {}", iso_milliseconds(since)), at).await
            }
            _ => Ok(()),
        }
    }

    pub async fn disable(&self, endpoint: &WebhookEndpoint, reason: &str, at: OffsetDateTime) -> Result<()> {
        if !self.config.disable_webhook_endpoint(endpoint.id, reason, at).await? {
            return Ok(());
        }

        metrics::ENDPOINTS_DISABLED.add(1);
        let message = format!("endpoint {} of tenant {} disabled: {reason}", endpoint.id, endpoint.tenant_id);
        self.log.write(LogLevel::Warning, "webhooks", &message, None);
        let event = events::endpoint_disabled(endpoint, reason, at);
        self.outbox.enqueue(endpoint.tenant_id, &event, at).await.map(drop)
    }
}
