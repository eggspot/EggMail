use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{BoxFuture, Clock, IpNetwork, MessageTracer, SecretProtector, SecretPurpose, ids};
use eggmail_http_client::{HostResolver, HttpClient, HttpClientOptions};
use eggmail_storage::records::{WebhookAttempt, WebhookEndpoint, WebhookEventDraft};
use eggmail_storage::{Storage, StorageEnvironment, StorageOptions};
use eggmail_testkit::{LoopbackHttp, ManualClock, PlainSecrets, RecordedLog};
use eggmail_webhooks::{
    AllowedNetworks, PlatformEndpoint, SigningSecret, WebhookDispatcher, WebhookDispatcherParts, WebhookOptions, WebhookSender,
    WebhookSenderOptions,
};
use rustls::RootCertStore;
use time::OffsetDateTime;
use time::macros::datetime;
use uuid::Uuid;

pub(crate) const NOW: OffsetDateTime = datetime!(2026-10-16 08:00 UTC);
pub(crate) const TENANT: Uuid = Uuid::from_u128(0xa);
pub(crate) const OTHER_TENANT: Uuid = Uuid::from_u128(0xb);
pub(crate) const DAY: Duration = Duration::from_secs(86_400);
pub(crate) const DELIVERED: &str = "message.delivered";

pub(crate) struct LoopbackForOneTenant;

impl AllowedNetworks for LoopbackForOneTenant {
    fn of_tenant(&self, tenant_id: Uuid) -> BoxFuture<'_, Arc<[IpNetwork]>> {
        let networks = if tenant_id == TENANT { vec!["127.0.0.0/8".parse().expect("a network")] } else { vec![] };
        Box::pin(async move { Arc::from(networks) })
    }
}

pub(crate) struct Loopback;

impl HostResolver for Loopback {
    fn resolve<'a>(&'a self, _host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async { Ok(vec![IpAddr::from([127, 0, 0, 1])]) })
    }
}

#[derive(Default)]
pub(crate) struct RigOptions {
    pub(crate) options: WebhookOptions,
    pub(crate) sender: WebhookSenderOptions,
    pub(crate) secrets: Option<Arc<dyn SecretProtector>>,
    pub(crate) tracer: Option<MessageTracer>,
    pub(crate) platform: Option<PlatformEndpoint>,
}

pub(crate) struct Rig {
    pub(crate) storage: Storage,
    pub(crate) receiver: LoopbackHttp,
    pub(crate) endpoint: WebhookEndpoint,
    pub(crate) dispatcher: Arc<WebhookDispatcher>,
    pub(crate) clock: Arc<ManualClock>,
    pub(crate) log: Arc<RecordedLog>,
}

impl Rig {
    pub(crate) async fn start(response: String, options: RigOptions) -> Self {
        let receiver = LoopbackHttp::answering(response).await;
        Self::start_with(receiver, options).await
    }

    pub(crate) async fn start_with(receiver: LoopbackHttp, options: RigOptions) -> Self {
        let clock = Arc::new(ManualClock::starting_at(NOW));
        let log = Arc::new(RecordedLog::default());
        let storage = open_storage(&clock).await;
        let RigOptions { options, sender, secrets, tracer, platform } = options;
        let parts = WebhookDispatcherParts {
            outbox: storage.webhooks.clone(),
            config: storage.config.clone(),
            platform,
            sender: Arc::new(sender_with(sender, clock.clone())),
            secrets: secrets.unwrap_or_else(|| Arc::new(PlainSecrets)),
            clock: clock.clone(),
            log: log.clone(),
            tracer: Arc::new(tracer.unwrap_or_else(MessageTracer::disabled)),
        };
        let dispatcher = WebhookDispatcher::new(parts, options);
        let endpoint = endpoint_at(TENANT, &receiver.url("/hook"));
        storage.config.upsert_webhook_endpoint(&endpoint).await.expect("the endpoint is saved");
        Self { storage, receiver, endpoint, dispatcher, clock, log }
    }

    pub(crate) async fn add_endpoint(&self, tenant_id: Uuid, url: &str) -> WebhookEndpoint {
        let endpoint = endpoint_at(tenant_id, url);
        self.storage.config.upsert_webhook_endpoint(&endpoint).await.expect("the endpoint is saved");
        endpoint
    }

    pub(crate) async fn add_event(&self) {
        self.add_event_for(TENANT, r#"{"data":{}}"#).await;
    }

    pub(crate) async fn add_event_for(&self, tenant_id: Uuid, payload_json: &str) -> Uuid {
        let event = WebhookEventDraft {
            event_id: ids::new_id(),
            event_type: DELIVERED.to_owned(),
            payload_json: payload_json.to_owned(),
        };
        let added = self.storage.webhooks.enqueue(tenant_id, &event, self.clock.now()).await;
        assert!(added.expect("the outbox is writable") > 0);
        event.event_id
    }

    pub(crate) async fn deliver(&self) -> usize {
        self.dispatcher.deliver_due().await.expect("the outbox is readable")
    }

    pub(crate) async fn attempts_to(&self, endpoint: &WebhookEndpoint) -> Vec<WebhookAttempt> {
        let attempts = self.storage.webhooks.attempts(endpoint.tenant_id, endpoint.id, 50).await;
        attempts.expect("the attempts are readable")
    }

    pub(crate) async fn last_attempt(&self) -> WebhookAttempt {
        self.attempts_to(&self.endpoint).await.into_iter().next().expect("an attempt")
    }

    pub(crate) async fn stored_endpoint(&self) -> WebhookEndpoint {
        let endpoint = self.storage.config.webhook_endpoint(self.endpoint.id).await;
        endpoint.expect("the endpoint is readable").expect("a known endpoint")
    }
}

pub(crate) async fn open_storage(clock: &Arc<ManualClock>) -> Storage {
    let environment = StorageEnvironment { clock: clock.clone(), ..StorageEnvironment::default() };
    Storage::open_in_memory(StorageOptions::default(), environment).await.expect("storage opens")
}

pub(crate) fn sender_with(options: WebhookSenderOptions, clock: Arc<dyn Clock>) -> WebhookSender {
    let http = HttpClientOptions::default();
    let client = HttpClient::start_with_resolver(RootCertStore::empty(), http, Arc::new(Loopback));
    WebhookSender::new(client.expect("supported protocol versions"), Arc::new(LoopbackForOneTenant), clock, options)
}

pub(crate) fn endpoint_at(tenant_id: Uuid, url: &str) -> WebhookEndpoint {
    let secret = SigningSecret::generate_text();
    let secret_protected = PlainSecrets.protect(secret.as_bytes(), SecretPurpose::WebhookSecret);
    WebhookEndpoint {
        id: ids::new_id(),
        tenant_id,
        url: url.to_owned(),
        secret_protected: secret_protected.expect("a protected secret"),
        event_types: vec!["*".to_owned()],
        enabled: true,
        disabled_reason: None,
        disabled_at: None,
        created_at: NOW,
        failing_since: None,
    }
}
