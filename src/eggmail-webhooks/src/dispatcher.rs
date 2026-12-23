use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::{Clock, LogLevel, MessageTracer, MtaLog, SecretProtector};
use eggmail_http_client::{HeaderMap, HeaderValue};
use eggmail_storage::Result;
use eggmail_storage::records::{WebhookAttempt, WebhookAttemptResult, WebhookEndpoint, WebhookOutboxItem};
use eggmail_storage::stores::config::ConfigStore;
use eggmail_storage::stores::webhooks::{PLATFORM_ENDPOINT_ID, WebhookOutbox};
use time::OffsetDateTime;
use uuid::Uuid;

use crate::call::{CallFailure, CallResult, CallTarget, WebhookCall};
use crate::endpoint_health::EndpointHealth;
use crate::running_calls::RunningCalls;
use crate::sender::WebhookSender;
use crate::signature::{SigningSecret, UnreadableSecrets, signing_secrets_of};
use crate::tracing::{finish_span, start_span};
use crate::{events, metrics};

const LOG_SOURCE: &str = "webhooks";
const JSON: HeaderValue = HeaderValue::from_static("application/json; charset=utf-8");
const MINUTE: Duration = Duration::from_secs(60);
const HOUR: Duration = Duration::from_secs(60 * 60);

#[derive(Debug, Clone)]
pub struct WebhookOptions {
    pub max_calls: usize,
    pub max_calls_per_endpoint: usize,
    pub batch_size: usize,
    pub poll_interval: Duration,
    pub lease: Duration,
    pub disable_after: Duration,
    pub retry_delays: Vec<Duration>,
    pub throttled_extra_delay: Duration,
}

impl Default for WebhookOptions {
    fn default() -> Self {
        Self {
            max_calls: 32,
            max_calls_per_endpoint: 4,
            batch_size: 64,
            poll_interval: Duration::from_millis(500),
            lease: 2 * MINUTE,
            disable_after: 5 * 24 * HOUR,
            retry_delays: vec![
                Duration::from_secs(5),
                5 * MINUTE,
                30 * MINUTE,
                2 * HOUR,
                5 * HOUR,
                10 * HOUR,
                10 * HOUR,
            ],
            throttled_extra_delay: MINUTE,
        }
    }
}

#[derive(Clone)]
pub struct PlatformEndpoint {
    pub url: String,
    pub secret: SigningSecret,
}

pub struct WebhookDispatcherParts {
    pub outbox: WebhookOutbox,
    pub config: ConfigStore,
    pub platform: Option<PlatformEndpoint>,
    pub sender: Arc<WebhookSender>,
    pub secrets: Arc<dyn SecretProtector>,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub tracer: Arc<MessageTracer>,
}

pub struct WebhookDispatcher {
    parts: WebhookDispatcherParts,
    health: EndpointHealth,
    options: WebhookOptions,
    owner: String,
}

impl WebhookDispatcher {
    pub fn new(parts: WebhookDispatcherParts, options: WebhookOptions) -> Arc<Self> {
        let (config, outbox, log) = (parts.config.clone(), parts.outbox.clone(), Arc::clone(&parts.log));
        let health = EndpointHealth::new(config, outbox, options.disable_after, log);
        let options = WebhookOptions {
            max_calls: options.max_calls.max(1),
            max_calls_per_endpoint: options.max_calls_per_endpoint.max(1),
            batch_size: options.batch_size.max(1),
            ..options
        };
        let owner = format!("webhooks-{}", Uuid::new_v4().simple());
        Arc::new(Self { parts, health, options, owner })
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub async fn run(self: Arc<Self>) {
        let mut calls = RunningCalls::default();
        loop {
            calls.collect_finished();
            let started = self.start_due(&mut calls).await.unwrap_or_else(|error| {
                self.parts.log.write(LogLevel::Error, LOG_SOURCE, "due events cannot be claimed", Some(&error));
                0
            });
            let is_full = calls.count() >= self.options.max_calls;
            if started > 0 && !is_full {
                continue;
            }

            tokio::select! {
                () = calls.next_finished(), if calls.count() > 0 => {}
                () = tokio::time::sleep(self.options.poll_interval), if !is_full => {}
            }
        }
    }

    pub async fn deliver_due(self: &Arc<Self>) -> Result<usize> {
        let mut calls = RunningCalls::default();
        let mut delivered = 0;
        loop {
            let started = self.start_due(&mut calls).await?;
            delivered += started;
            if calls.count() == 0 {
                return Ok(delivered);
            }

            if started == 0 || calls.count() >= self.options.max_calls {
                calls.next_finished().await;
                calls.collect_finished();
            }
        }
    }

    async fn start_due(self: &Arc<Self>, calls: &mut RunningCalls) -> Result<usize> {
        let free = self.options.max_calls.saturating_sub(calls.count()).min(self.options.batch_size);
        if free == 0 {
            return Ok(0);
        }

        let limit = self.options.max_calls_per_endpoint;
        let busy = calls.endpoints_with(limit);
        let (outbox, now) = (&self.parts.outbox, self.parts.clock.now());
        let items = outbox.claim_except_for(&busy, &self.owner, free, now, self.options.lease).await?;
        let mut started = 0;
        let mut waiting = Vec::new();
        for item in items {
            if calls.count_to(item.endpoint_id) >= limit {
                waiting.push(item.id);
                continue;
            }

            started += 1;
            calls.start(item.endpoint_id, Arc::clone(self).deliver_or_log(item));
        }

        metrics::CLAIMED.add(started as u64);
        outbox.give_back(&self.owner, &waiting).await?;
        Ok(started)
    }

    async fn deliver_or_log(self: Arc<Self>, item: WebhookOutboxItem) {
        if let Err(error) = self.deliver(&item).await {
            let message = format!("event {} could not be recorded; it is tried again", item.id);
            self.parts.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
        }
    }

    async fn deliver(&self, item: &WebhookOutboxItem) -> Result<()> {
        let now = self.parts.clock.now();
        if item.endpoint_id == PLATFORM_ENDPOINT_ID {
            return self.deliver_to_platform(item, now).await;
        }

        let endpoint = self.parts.config.webhook_endpoint(item.endpoint_id).await?;
        let Some(endpoint) = endpoint.filter(|endpoint| endpoint.enabled) else {
            return self.finish(item, now, &uncalled(CallFailure::EndpointUnavailable), Next::GiveUp).await;
        };
        let secrets = match signing_secrets_of(&endpoint, self.parts.secrets.as_ref()) {
            Ok(secrets) => secrets,
            Err(error) => return self.finish_unsigned(item, &endpoint, now, error).await,
        };
        let result = self.call(item, CallTarget::Tenant(&endpoint), &secrets, now).await;
        match result.failure {
            None => {
                self.finish(item, now, &result, Next::Done).await?;
                self.health.record_success(&endpoint).await
            }
            Some(CallFailure::Gone) => {
                self.finish(item, now, &result, Next::GiveUp).await?;
                self.health.disable(&endpoint, "The receiver answered 410 Gone", now).await
            }
            Some(failure) => {
                self.finish(item, now, &result, self.next_after(item, failure)).await?;
                self.health.record_failure(&endpoint, now).await
            }
        }
    }

    async fn deliver_to_platform(&self, item: &WebhookOutboxItem, now: OffsetDateTime) -> Result<()> {
        let Some(PlatformEndpoint { url, secret }) = &self.parts.platform else {
            return self.finish(item, now, &uncalled(CallFailure::EndpointUnavailable), Next::GiveUp).await;
        };
        let result = self.call(item, CallTarget::Platform(url), std::slice::from_ref(secret), now).await;
        let next = result.failure.map_or(Next::Done, |failure| self.next_after(item, failure));
        self.finish(item, now, &result, next).await
    }

    async fn call(
        &self,
        item: &WebhookOutboxItem,
        target: CallTarget<'_>,
        secrets: &[SigningSecret],
        at: OffsetDateTime,
    ) -> CallResult {
        let span = start_span(&self.parts.tracer, item);
        let call = WebhookCall {
            target,
            webhook_id: &events::webhook_id_of(item.event_id),
            payload: Bytes::copy_from_slice(item.payload_json.as_bytes()),
            content_type: JSON,
            extra_headers: HeaderMap::new(),
            secrets,
            at,
        };
        let result = self.parts.sender.send(call).await;
        finish_span(span, &result);
        metrics::DELIVERY_DURATION.record(result.duration.as_secs_f64());
        result
    }

    async fn finish_unsigned(
        &self,
        item: &WebhookOutboxItem,
        endpoint: &WebhookEndpoint,
        now: OffsetDateTime,
        error: UnreadableSecrets,
    ) -> Result<()> {
        let message = format!("the signing secret of endpoint {} cannot be read", endpoint.id);
        self.parts.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
        let failure = CallFailure::SecretUnreadable;
        let next = if error.is_temporary() { self.next_after(item, failure) } else { Next::GiveUp };
        self.finish(item, now, &uncalled(failure), next).await
    }

    fn next_after(&self, item: &WebhookOutboxItem, failure: CallFailure) -> Next {
        let attempts_made = usize::try_from(item.attempt).unwrap_or(usize::MAX);
        let Some(delay) = self.options.retry_delays.get(attempts_made) else {
            return Next::GiveUp;
        };
        let extra =
            if failure == CallFailure::Throttled { self.options.throttled_extra_delay } else { Duration::ZERO };
        Next::RetryIn(*delay + extra)
    }

    async fn finish(
        &self,
        item: &WebhookOutboxItem,
        at: OffsetDateTime,
        call: &CallResult,
        next: Next,
    ) -> Result<()> {
        let (outcome, result) = match next {
            Next::Done => ("delivered", WebhookAttemptResult::Delivered),
            Next::RetryIn(delay) => ("retry", WebhookAttemptResult::RetryAt(at + delay)),
            Next::GiveUp => ("failed", WebhookAttemptResult::Failed),
        };
        metrics::DELIVERIES.add_for(&[outcome], 1);
        if let Some(failure) = call.failure {
            metrics::FAILURES.add_for(&[failure.metric_reason()], 1);
        }

        let attempt = WebhookAttempt {
            outbox_id: item.id,
            at,
            status_code: call.status,
            duration: call.duration,
            error_class: call.failure.map(|failure| failure.to_string()),
            response_snippet: call.response_snippet.clone(),
            event_type: None,
        };
        self.parts.outbox.complete(item.id, &attempt, result).await
    }
}

enum Next {
    Done,
    RetryIn(Duration),
    GiveUp,
}

fn uncalled(failure: CallFailure) -> CallResult {
    CallResult { status: None, failure: Some(failure), response_snippet: None, duration: Duration::ZERO }
}
