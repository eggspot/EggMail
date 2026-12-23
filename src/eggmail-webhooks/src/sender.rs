use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{BoxFuture, Clock, IpNetwork};
use eggmail_http_client::header::{CONTENT_TYPE, InvalidHeaderValue, USER_AGENT};
use eggmail_http_client::{
    HeaderMap, HeaderName, HeaderValue, HttpClient, HttpRequest, HttpResponse, Method, Reach, ResponseBody, Url,
};
use tokio::time::{Instant, timeout_at};
use uuid::Uuid;

use crate::call::{CallFailure, CallResult, CallTarget, WebhookCall};
use crate::signature::sign;

const ID_HEADER: HeaderName = HeaderName::from_static("webhook-id");
const TIMESTAMP_HEADER: HeaderName = HeaderName::from_static("webhook-timestamp");
const SIGNATURE_HEADER: HeaderName = HeaderName::from_static("webhook-signature");
const DEFAULT_USER_AGENT: &str = "EggMail-Webhooks/1.0";

pub trait AllowedNetworks: Send + Sync {
    fn of_tenant(&self, tenant_id: Uuid) -> BoxFuture<'_, Arc<[IpNetwork]>>;
}

pub struct NoAllowedNetworks;

impl AllowedNetworks for NoAllowedNetworks {
    fn of_tenant(&self, _tenant_id: Uuid) -> BoxFuture<'_, Arc<[IpNetwork]>> {
        Box::pin(async { Arc::from([]) })
    }
}

#[derive(Debug, Clone)]
pub struct WebhookSenderOptions {
    pub timeout: Duration,
    pub max_snippet_bytes: usize,
    pub user_agent: HeaderValue,
}

impl Default for WebhookSenderOptions {
    fn default() -> Self {
        Self {
            timeout: Duration::from_secs(15),
            max_snippet_bytes: 1024,
            user_agent: HeaderValue::from_static(DEFAULT_USER_AGENT),
        }
    }
}

pub struct WebhookSender {
    client: HttpClient,
    allowed_networks: Arc<dyn AllowedNetworks>,
    clock: Arc<dyn Clock>,
    options: WebhookSenderOptions,
}

impl WebhookSender {
    pub fn new(
        client: HttpClient,
        allowed_networks: Arc<dyn AllowedNetworks>,
        clock: Arc<dyn Clock>,
        options: WebhookSenderOptions,
    ) -> Self {
        Self { client, allowed_networks, clock, options }
    }

    pub async fn send(&self, call: WebhookCall<'_>) -> CallResult {
        let started = self.clock.monotonic();
        let deadline = Instant::now() + self.options.timeout;
        let answer = timeout_at(deadline, self.request(call)).await.unwrap_or(Err(CallFailure::Timeout));
        let (status, failure, response_snippet) = match answer {
            Ok(response) => (
                Some(response.status.as_u16()),
                CallFailure::of_status(response.status),
                timeout_at(deadline, self.snippet_of(response.body)).await.ok().flatten(),
            ),
            Err(failure) => (None, Some(failure), None),
        };
        CallResult { status, failure, response_snippet, duration: self.clock.elapsed_since(started) }
    }

    async fn request(&self, call: WebhookCall<'_>) -> Result<HttpResponse, CallFailure> {
        let (url, reach) = match call.target {
            CallTarget::Tenant(endpoint) => {
                let networks = self.allowed_networks.of_tenant(endpoint.tenant_id).await;
                (endpoint.url.as_str(), Reach::public_and(networks))
            }
            CallTarget::Platform(url) => (url, Reach::Anywhere),
        };
        let url = Url::parse(url).map_err(|_| CallFailure::Broken)?;
        let headers = headers_of(&call, &self.options.user_agent).map_err(|_| CallFailure::Broken)?;
        let request = HttpRequest { method: Method::POST, url: &url, headers, body: call.payload, reach };
        self.client.send(request).await.map_err(|error| CallFailure::from(&error))
    }

    async fn snippet_of(&self, body: ResponseBody) -> Option<String> {
        let content = body.read(self.options.max_snippet_bytes).await.ok()?;
        let text = String::from_utf8_lossy(&content.bytes).replace('\0', " ");
        (!text.is_empty()).then_some(text)
    }
}

fn headers_of(call: &WebhookCall<'_>, user_agent: &HeaderValue) -> Result<HeaderMap, InvalidHeaderValue> {
    let at = call.at.unix_timestamp();
    let signature = sign(call.webhook_id, at, &call.payload, call.secrets);
    let mut headers = call.extra_headers.clone();
    headers.insert(CONTENT_TYPE, call.content_type.clone());
    headers.insert(USER_AGENT, user_agent.clone());
    headers.insert(ID_HEADER, HeaderValue::from_str(call.webhook_id)?);
    headers.insert(TIMESTAMP_HEADER, HeaderValue::from(at));
    headers.insert(SIGNATURE_HEADER, HeaderValue::try_from(signature)?);
    Ok(headers)
}
