use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::{LogLevel, MtaLog, SecretProtector};
use eggmail_http_client::{HeaderMap, HeaderValue};
use eggmail_storage::records::{InboundMessage, InboundRoute, InboundWebhookFormat, WebhookEndpoint};
use eggmail_storage::stores::config::ConfigStore;
use eggmail_storage::stores::webhooks::WebhookOutbox;
use eggmail_storage::{Result, StorageError};
use eggmail_webhooks::{
    CallFailure, CallTarget, EndpointHealth, UnreadableSecrets, WebhookCall, WebhookSender, metrics, signing_secrets_of,
};
use tokio::time::timeout;

use super::result::ActionResult;
use super::webhook_payload::{self, MAX_PAYLOAD_BYTES, PayloadLimits};
use crate::inbound::receiver::LOG_SOURCE;
use crate::settings::Settings;

const JSON: HeaderValue = HeaderValue::from_static("application/json; charset=utf-8");
const MESSAGE: HeaderValue = HeaderValue::from_static("message/rfc822");
const BOOKKEEPING_LIMIT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub struct WebhookActionOptions {
    pub max_text_bytes: usize,
    pub max_raw_bytes: usize,
    pub api_base_url: Option<String>,
    pub throttled_extra_delay: Duration,
    pub disable_endpoint_after: Duration,
}

impl WebhookActionOptions {
    pub fn of_settings(settings: &Settings) -> Self {
        Self {
            max_text_bytes: settings.inbound.max_webhook_text_bytes,
            max_raw_bytes: settings.inbound.max_webhook_raw_bytes,
            api_base_url: settings.inbound.api_base_url.clone(),
            throttled_extra_delay: settings.webhooks.dispatcher.throttled_extra_delay,
            disable_endpoint_after: settings.webhooks.dispatcher.disable_after,
        }
    }
}

pub struct WebhookActionServices {
    pub config: ConfigStore,
    pub outbox: WebhookOutbox,
    pub sender: Arc<WebhookSender>,
    pub secrets: Arc<dyn SecretProtector>,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
}

pub struct WebhookAction {
    services: WebhookActionServices,
    health: EndpointHealth,
    options: WebhookActionOptions,
}

struct Body {
    webhook_id: String,
    payload: Bytes,
    content_type: HeaderValue,
    extra_headers: HeaderMap,
}

impl WebhookAction {
    pub fn new(services: WebhookActionServices, options: WebhookActionOptions) -> Self {
        let (config, outbox) = (services.config.clone(), services.outbox.clone());
        let health =
            EndpointHealth::new(config, outbox, options.disable_endpoint_after, Arc::clone(&services.log));
        Self { services, health, options }
    }

    pub(super) async fn run(
        &self,
        message: &InboundMessage,
        route: &InboundRoute,
        raw: &Bytes,
    ) -> Result<ActionResult> {
        let endpoint = match route.webhook_endpoint_id {
            Some(endpoint_id) => self.services.config.webhook_endpoint(endpoint_id).await?,
            None => None,
        };
        let Some(endpoint) = endpoint else {
            return Ok(ActionResult::retry("endpoint_missing"));
        };
        if endpoint.tenant_id != message.tenant_id {
            return Ok(ActionResult::Failed("endpoint_not_of_tenant"));
        }

        if !endpoint.enabled {
            return Ok(ActionResult::retry("endpoint_disabled"));
        }

        if route.webhook_format == InboundWebhookFormat::RawMime && raw.len() > self.options.max_raw_bytes {
            return Ok(ActionResult::Failed("too_large_for_raw_webhook"));
        }

        Ok(self.call(message, &endpoint, self.body_of(message, route.webhook_format, raw)).await)
    }

    fn body_of(&self, message: &InboundMessage, format: InboundWebhookFormat, raw: &Bytes) -> Body {
        let webhook_id = webhook_payload::webhook_id(message.id, message.retry_generation);
        match format {
            InboundWebhookFormat::RawMime => Body {
                webhook_id,
                payload: raw.clone(),
                content_type: MESSAGE,
                extra_headers: webhook_payload::raw_headers(message),
            },
            InboundWebhookFormat::Json => {
                let limits = PayloadLimits {
                    max_text_bytes: self.options.max_text_bytes,
                    max_payload_bytes: MAX_PAYLOAD_BYTES,
                    api_base_url: self.options.api_base_url.as_deref(),
                };
                let payload = webhook_payload::json(message, raw, &webhook_id, limits).into();
                Body { webhook_id, payload, content_type: JSON, extra_headers: HeaderMap::new() }
            }
        }
    }

    async fn call(&self, message: &InboundMessage, endpoint: &WebhookEndpoint, body: Body) -> ActionResult {
        let secrets = match signing_secrets_of(endpoint, self.services.secrets.as_ref()) {
            Ok(secrets) => secrets,
            Err(error) => return self.unsigned(message, endpoint, error),
        };
        let now = self.services.clock.now();
        let call = WebhookCall {
            target: CallTarget::Tenant(endpoint),
            webhook_id: &body.webhook_id,
            payload: body.payload,
            content_type: body.content_type,
            extra_headers: body.extra_headers,
            secrets: &secrets,
            at: now,
        };
        let result = self.services.sender.send(call).await;
        metrics::DELIVERY_DURATION.record(result.duration.as_secs_f64());
        let Some(failure) = result.failure else {
            self.keep_note(endpoint, self.health.record_success(endpoint)).await;
            return ActionResult::Delivered;
        };
        if failure == CallFailure::Gone {
            let switched_off = self.health.disable(endpoint, "The receiver answered 410 Gone", now);
            self.keep_note(endpoint, switched_off).await;
        } else {
            self.keep_note(endpoint, self.health.record_failure(endpoint, now)).await;
        }

        let extra_delay = match failure {
            CallFailure::Throttled => self.options.throttled_extra_delay,
            _ => Duration::ZERO,
        };
        ActionResult::Retry { error: format!("webhook_{failure}").into(), extra_delay }
    }

    fn unsigned(
        &self,
        message: &InboundMessage,
        endpoint: &WebhookEndpoint,
        error: UnreadableSecrets,
    ) -> ActionResult {
        let text = format!(
            "inbound message {}: the signing secret of webhook endpoint {} cannot be read",
            message.id.simple(),
            endpoint.id.simple()
        );
        self.services.log.write(LogLevel::Error, LOG_SOURCE, &text, Some(&error));
        match error {
            UnreadableSecrets::Protected(_) => ActionResult::retry("secret_unreadable"),
            UnreadableSecrets::Invalid => ActionResult::Failed("secret_unreadable"),
        }
    }

    async fn keep_note(&self, endpoint: &WebhookEndpoint, note: impl Future<Output = Result<()>>) {
        let error = match timeout(BOOKKEEPING_LIMIT, note).await {
            Ok(Ok(())) => return,
            Ok(Err(error)) => error,
            Err(_) => StorageError::unavailable("the storage did not answer in time"),
        };
        let text = format!("the answer of webhook endpoint {} could not be noted", endpoint.id.simple());
        self.services.log.write(LogLevel::Warning, LOG_SOURCE, &text, Some(&error));
    }
}
