use std::collections::VecDeque;
use std::io;
use std::net::IpAddr;
use std::ops::Deref;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::{BoxFuture, IpNetwork, SecretError, SecretProtector, SecretPurpose, ids};
use eggmail_http_client::{HostResolver, HttpClient, HttpClientOptions};
use eggmail_server::inbound::actions::{
    ActionResult, ActionRunner, ActionRunnerOptions, ActionServices, ForwardAction, WebhookAction,
    WebhookActionOptions, WebhookActionServices,
};
use eggmail_server::stored_bodies::StoredBodies;
use eggmail_storage::StorageError;
use eggmail_storage::records::{
    Domain, DomainStatus, InboundActionKind, InboundActionState, InboundAuthResults, InboundDmarcDisposition,
    InboundMatchKind, InboundMessage, InboundMessageDraft, InboundRetryResult, InboundRoute, InboundVerdict,
    InboundWebhookFormat, Tenant, WebhookEndpoint,
};
use eggmail_testkit::{LoopbackHttp, PlainSecrets, ReceivedCall, http_response};
use eggmail_webhooks::{AllowedNetworks, WebhookSender, WebhookSenderOptions};
use rustls::RootCertStore;
use tokio::sync::watch;
use uuid::Uuid;

use crate::inbound_rig::{CLIENT, RouteTo, route};
use crate::settings_rig::valid;
use crate::stores::{START, TestStore};

pub(crate) const DOMAIN: &str = "example.com";
pub(crate) const ENVELOPE_FROM: &str = "alice@sender.test";
pub(crate) const TARGET: &str = "target@example.org";
pub(crate) const SECRET: &str = "whsec_c2VjcmV0LWZvci10ZXN0cy0xMjM0NTY3ODkwMTI=";

const QUICK_POLL: Duration = Duration::from_millis(20);
const LONGEST_WAIT: Duration = Duration::from_secs(60);
const THREE_RETRIES: [Duration; 3] = [Duration::from_secs(10), Duration::from_mins(1), Duration::from_mins(10)];

pub(crate) async fn eventually(description: &str, mut is_met: impl AsyncFnMut() -> bool) {
    let waiting = async {
        while !is_met().await {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let is_in_time = tokio::time::timeout(LONGEST_WAIT, waiting).await.is_ok();
    assert!(is_in_time, "still not: {description}");
}

pub(crate) fn simple_message() -> String {
    message_with_body("Hi there")
}

pub(crate) fn message_with_body(body: &str) -> String {
    format!(
        "From: Alice <alice@sender.test>\r\nTo: support@example.com\r\nSubject: Hello\r\n\
         Message-ID: <m1@sender.test>\r\nDate: Fri, 16 Oct 2026 07:59:00 +0000\r\n\
         Content-Type: text/plain; charset=utf-8\r\n\r\n{body}\r\n"
    )
}

pub(crate) fn authenticated() -> InboundAuthResults {
    InboundAuthResults {
        spf: InboundVerdict::Pass,
        spf_domain: Some("sender.test".to_owned()),
        spf_helo: InboundVerdict::Pass,
        dkim: InboundVerdict::Pass,
        dkim_domain: Some("sender.test".to_owned()),
        dmarc: InboundVerdict::Pass,
        dmarc_policy: Some("reject".to_owned()),
        arc: InboundVerdict::None,
    }
}

pub(crate) struct Inbox {
    pub(crate) store: TestStore,
    pub(crate) tenant: Tenant,
    pub(crate) domain: Domain,
    pub(crate) route: InboundRoute,
}

impl Inbox {
    pub(crate) async fn open(store: TestStore, action_kind: InboundActionKind) -> Self {
        let inbox = Self::without_saved_route(store, action_kind).await;
        inbox.save_route().await;
        inbox
    }

    async fn without_saved_route(store: TestStore, action_kind: InboundActionKind) -> Self {
        let tenant = store.add_tenant("Acme", START, true).await;
        let domain = store.add_domain(&tenant, DOMAIN, DomainStatus::Verified).await;
        store.receive_at(&domain, |_| {}).await;
        let route = InboundRoute { forward_to: targets_for(action_kind), ..catch_all(&tenant, &domain, action_kind) };
        Self { store, tenant, domain, route }
    }

    async fn save_route(&self) {
        self.store.add_route(self.route.clone()).await;
    }

    pub(crate) async fn receive(&self, raw: impl Into<Vec<u8>>) -> InboundMessage {
        self.receive_as(raw, |_| {}).await
    }

    pub(crate) async fn receive_as(
        &self,
        raw: impl Into<Vec<u8>>,
        change: impl FnOnce(&mut InboundMessageDraft),
    ) -> InboundMessage {
        let id = self.deliver_as(raw, change).await;
        self.message(id).await
    }

    pub(crate) async fn deliver_as(
        &self,
        raw: impl Into<Vec<u8>>,
        change: impl FnOnce(&mut InboundMessageDraft),
    ) -> Uuid {
        let mut draft = InboundMessageDraft {
            id: ids::new_id_at(self.store.now()),
            tenant_id: self.route.tenant_id,
            domain_id: self.domain.id,
            domain: self.domain.name.clone(),
            received_at: self.store.now(),
            remote_address: CLIENT.to_owned(),
            helo: Some("mail.sender.test".to_owned()),
            tls_used: true,
            envelope_from: ENVELOPE_FROM.to_owned(),
            envelope_to: "support@example.com".to_owned(),
            subject: Some("Hello".to_owned()),
            auth: authenticated(),
            disposition: InboundDmarcDisposition::None,
            route_id: Some(self.route.id),
            action_kind: self.route.action_kind,
            raw: Bytes::from(raw.into()),
            note: None,
        };
        change(&mut draft);
        let id = draft.id;
        self.store.inbound.accept(vec![draft]).await.expect("the message is kept");
        id
    }

    pub(crate) async fn message(&self, id: Uuid) -> InboundMessage {
        let message = self.store.inbound.message(self.tenant.id, id).await;
        message.expect("the inbound messages are readable").expect("the message is known")
    }

    pub(crate) async fn change_route(&self, change: impl FnOnce(&mut InboundRoute)) -> InboundRoute {
        let mut route = InboundRoute { updated_at: self.store.now(), ..self.route.clone() };
        change(&mut route);
        self.store.add_route(route.clone()).await;
        route
    }

    pub(crate) async fn in_state(&self, state: InboundActionState) -> Vec<InboundMessage> {
        let received = self.store.received(&self.tenant).await;
        received.into_iter().filter(|message| message.action_state == state).collect()
    }

    pub(crate) async fn retry(&self, message: &InboundMessage) {
        let asked = self.store.inbound.retry(message.tenant_id, message.id, self.store.now()).await;
        assert_eq!(asked.expect("the message can be changed"), InboundRetryResult::Queued);
    }
}

fn targets_for(action_kind: InboundActionKind) -> Vec<String> {
    if action_kind == InboundActionKind::Forward { vec![TARGET.to_owned()] } else { Vec::new() }
}

pub(crate) fn catch_all(tenant: &Tenant, domain: &Domain, action_kind: InboundActionKind) -> InboundRoute {
    let to = RouteTo { order: 10, match_kind: InboundMatchKind::CatchAll, local_part: None, action_kind };
    route(tenant, domain, to)
}

pub(crate) struct ActionSetup {
    pub(crate) settings: Vec<(&'static str, &'static str)>,
    pub(crate) retry_delays: Vec<Duration>,
    pub(crate) receives_mail: bool,
    pub(crate) action_kind: InboundActionKind,
    pub(crate) webhook_format: InboundWebhookFormat,
    pub(crate) blocks_loopback: bool,
}

impl Default for ActionSetup {
    fn default() -> Self {
        Self {
            settings: Vec::new(),
            retry_delays: THREE_RETRIES.to_vec(),
            receives_mail: true,
            action_kind: InboundActionKind::Webhook,
            webhook_format: InboundWebhookFormat::Json,
            blocks_loopback: false,
        }
    }
}

pub(crate) struct ActionRig {
    pub(crate) inbox: Inbox,
    pub(crate) receiver: Receiver,
    pub(crate) endpoint: WebhookEndpoint,
    pub(crate) forwarder: Arc<ScriptedForwarder>,
    pub(crate) secrets: Arc<InterruptibleSecrets>,
    pub(crate) runner: Arc<ActionRunner>,
    setup: ActionSetup,
}

impl Deref for ActionRig {
    type Target = Inbox;

    fn deref(&self) -> &Inbox {
        &self.inbox
    }
}

impl ActionRig {
    pub(crate) async fn start(store: TestStore) -> Self {
        Self::start_with(store, ActionSetup::default()).await
    }

    pub(crate) async fn start_with_settings(store: TestStore, settings: &[(&'static str, &'static str)]) -> Self {
        Self::start_with(store, ActionSetup { settings: settings.to_vec(), ..ActionSetup::default() }).await
    }

    pub(crate) async fn start_forwarding(store: TestStore) -> Self {
        let action_kind = InboundActionKind::Forward;
        Self::start_with(store, ActionSetup { action_kind, ..ActionSetup::default() }).await
    }

    pub(crate) async fn start_with(store: TestStore, setup: ActionSetup) -> Self {
        let mut inbox = Inbox::without_saved_route(store, setup.action_kind).await;
        let receiver = Receiver::start().await;
        let endpoint = endpoint_of(&inbox.tenant, &receiver.http.url("/inbound"));
        inbox.store.save_endpoint(&endpoint).await;
        if setup.action_kind == InboundActionKind::Webhook {
            inbox.route.webhook_endpoint_id = Some(endpoint.id);
            inbox.route.webhook_format = setup.webhook_format;
        }

        inbox.save_route().await;
        let forwarder = Arc::new(ScriptedForwarder::default());
        let secrets = Arc::new(InterruptibleSecrets::default());
        let runner = new_runner(&inbox.store, forwarder.clone(), &secrets, &setup);
        Self { inbox, receiver, endpoint, forwarder, secrets, runner, setup }
    }

    pub(crate) fn another_runner(&self) -> Arc<ActionRunner> {
        new_runner(&self.store, self.forwarder.clone(), &self.secrets, &self.setup)
    }

    pub(crate) fn runner_with(&self, setup: ActionSetup) -> Arc<ActionRunner> {
        new_runner(&self.store, self.forwarder.clone(), &self.secrets, &setup)
    }

    pub(crate) async fn run_due(&self) -> usize {
        self.runner.run_due().await.expect("the actions can be claimed")
    }

    pub(crate) async fn stored_endpoint(&self) -> WebhookEndpoint {
        let endpoint = self.store.config.webhook_endpoint(self.endpoint.id).await;
        endpoint.expect("the endpoint is readable").expect("a known endpoint")
    }

    pub(crate) async fn change_endpoint(&self, change: impl FnOnce(&mut WebhookEndpoint)) {
        let mut endpoint = self.endpoint.clone();
        change(&mut endpoint);
        self.store.save_endpoint(&endpoint).await;
    }

    pub(crate) async fn listen_for_failures(&self) {
        self.store.add_webhook_for(&self.tenant, &["inbound.action.failed"]).await;
    }
}

impl TestStore {
    pub(crate) async fn save_endpoint(&self, endpoint: &WebhookEndpoint) {
        self.config.upsert_webhook_endpoint(endpoint).await.expect("the endpoint is saved");
    }
}

pub(crate) fn endpoint_of(tenant: &Tenant, url: &str) -> WebhookEndpoint {
    WebhookEndpoint {
        id: ids::new_id(),
        tenant_id: tenant.id,
        url: url.to_owned(),
        secret_protected: protected(SECRET),
        event_types: vec!["message.delivered".to_owned()],
        enabled: true,
        disabled_reason: None,
        disabled_at: None,
        created_at: START,
        failing_since: None,
    }
}

pub(crate) fn protected(secret: &str) -> Vec<u8> {
    PlainSecrets.protect(secret.as_bytes(), SecretPurpose::WebhookSecret).expect("a protected secret")
}

pub(crate) fn runner_forwarding_with(store: &TestStore, forwarder: Arc<dyn ForwardAction>) -> Arc<ActionRunner> {
    new_runner(store, forwarder, &Arc::default(), &ActionSetup::default())
}

fn new_runner(
    store: &TestStore,
    forwarder: Arc<dyn ForwardAction>,
    secrets: &Arc<InterruptibleSecrets>,
    setup: &ActionSetup,
) -> Arc<ActionRunner> {
    let receives_mail = if setup.receives_mail { "true" } else { "false" };
    let mut values = vec![("Inbound:Enabled", receives_mail), ("Hostname", "mx.egg.test")];
    values.extend(&setup.settings);
    let settings = valid(&values);
    let client = HttpClient::start_with_resolver(
        RootCertStore::empty(),
        HttpClientOptions::default(),
        Arc::new(EveryNameIsLoopback),
    );
    let networks = if setup.blocks_loopback { Vec::new() } else { vec!["127.0.0.0/8".parse().expect("a network")] };
    let sender = WebhookSender::new(
        client.expect("supported protocol versions"),
        Arc::new(SameNetworksForAll(networks.into())),
        store.clock.clone(),
        WebhookSenderOptions::default(),
    );
    let webhook = WebhookActionServices {
        config: store.config.clone(),
        outbox: store.webhooks.clone(),
        sender: Arc::new(sender),
        secrets: secrets.clone(),
        clock: store.clock.clone(),
        log: store.log.clone(),
    };
    let services = ActionServices {
        storage: Arc::clone(&store.storage),
        bodies: StoredBodies::default(),
        webhook: WebhookAction::new(webhook, WebhookActionOptions::of_settings(&settings)),
        forwarder,
        clock: store.clock.clone(),
        log: store.log.clone(),
    };
    let options = ActionRunnerOptions {
        poll_interval: QUICK_POLL,
        retry_delays: setup.retry_delays.clone(),
        time_to_finish: Duration::ZERO,
        ..ActionRunnerOptions::of_settings(&settings)
    };
    ActionRunner::new(services, options)
}

pub(crate) struct RunnerLoop {
    stop: watch::Sender<bool>,
    running: tokio::task::JoinHandle<()>,
}

impl RunnerLoop {
    pub(crate) fn start(runner: &Arc<ActionRunner>) -> Self {
        let (stop, mut stopped) = watch::channel(false);
        let runner = Arc::clone(runner);
        let running = tokio::spawn(async move {
            let stopped = async move {
                let _ = stopped.wait_for(|is_stopped| *is_stopped).await;
            };
            runner.run(stopped).await;
        });
        Self { stop, running }
    }

    pub(crate) async fn stop(self) {
        self.stop.send_replace(true);
        self.has_ended().await;
    }

    pub(crate) fn stopper(&self) -> watch::Sender<bool> {
        self.stop.clone()
    }

    pub(crate) async fn has_ended(self) {
        let ended = tokio::time::timeout(LONGEST_WAIT, self.running).await;
        ended.expect("the runner stops in time").expect("the runner does not panic");
    }
}

struct EveryNameIsLoopback;

impl HostResolver for EveryNameIsLoopback {
    fn resolve<'a>(&'a self, _host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async { Ok(vec![IpAddr::from([127, 0, 0, 1])]) })
    }
}

struct SameNetworksForAll(Arc<[IpNetwork]>);

impl AllowedNetworks for SameNetworksForAll {
    fn of_tenant(&self, _tenant_id: Uuid) -> BoxFuture<'_, Arc<[IpNetwork]>> {
        Box::pin(async { Arc::clone(&self.0) })
    }
}

#[derive(Default)]
pub(crate) struct InterruptibleSecrets {
    is_down: AtomicBool,
}

impl InterruptibleSecrets {
    pub(crate) fn set_down(&self, is_down: bool) {
        self.is_down.store(is_down, Ordering::Release);
    }
}

impl SecretProtector for InterruptibleSecrets {
    fn protect(&self, plaintext: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        PlainSecrets.protect(plaintext, purpose)
    }

    fn unprotect(&self, protected: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        if self.is_down.load(Ordering::Acquire) {
            return Err(SecretError::Unavailable);
        }

        PlainSecrets.unprotect(protected, purpose)
    }
}

type Forwarding = dyn Fn() -> Result<ActionResult, StorageError> + Send + Sync;

pub(crate) struct ScriptedForwarder {
    result: Mutex<Arc<Forwarding>>,
    routes: Mutex<Vec<Uuid>>,
}

impl Default for ScriptedForwarder {
    fn default() -> Self {
        Self { result: Mutex::new(Arc::new(|| Ok(ActionResult::Forwarded(ids::new_id())))), routes: Mutex::default() }
    }
}

impl ScriptedForwarder {
    pub(crate) fn answers(&self, result: ActionResult) {
        self.answers_with(move || Ok(result.clone()));
    }

    pub(crate) fn answers_with(&self, result: impl Fn() -> Result<ActionResult, StorageError> + Send + Sync + 'static) {
        *self.result.lock().unwrap_or_else(PoisonError::into_inner) = Arc::new(result);
    }

    pub(crate) fn routes(&self) -> Vec<Uuid> {
        self.routes.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }
}

impl ForwardAction for ScriptedForwarder {
    fn forward<'a>(
        &'a self,
        _message: &'a InboundMessage,
        route: &'a InboundRoute,
        _raw: &'a Bytes,
    ) -> BoxFuture<'a, Result<ActionResult, StorageError>> {
        self.routes.lock().unwrap_or_else(PoisonError::into_inner).push(route.id);
        let result = Arc::clone(&self.result.lock().unwrap_or_else(PoisonError::into_inner));
        Box::pin(async move { result() })
    }
}

pub(crate) struct Receiver {
    pub(crate) http: LoopbackHttp,
    desk: Arc<Desk>,
}

struct Desk {
    script: Mutex<Script>,
    is_released: watch::Sender<bool>,
}

struct Script {
    statuses: VecDeque<u16>,
    last: u16,
    calls_to_hold: usize,
    open_calls: usize,
    most_open_calls: usize,
}

impl Receiver {
    pub(crate) async fn start() -> Self {
        let script =
            Script { statuses: VecDeque::new(), last: 200, calls_to_hold: 0, open_calls: 0, most_open_calls: 0 };
        let desk = Arc::new(Desk { script: Mutex::new(script), is_released: watch::Sender::new(true) });
        let answering = Arc::clone(&desk);
        let http = LoopbackHttp::answering_later(move |_| Arc::clone(&answering).answer()).await;
        Self { http, desk }
    }

    pub(crate) fn answers(&self, statuses: &[u16]) {
        self.desk.lock().statuses.extend(statuses);
    }

    pub(crate) fn hold(&self, calls: usize) {
        self.desk.lock().calls_to_hold = calls;
        self.desk.is_released.send_replace(false);
    }

    pub(crate) fn release(&self) {
        self.desk.lock().calls_to_hold = 0;
        self.desk.is_released.send_replace(true);
    }

    pub(crate) fn most_open_calls(&self) -> usize {
        self.desk.lock().most_open_calls
    }

    pub(crate) fn calls(&self) -> Vec<ReceivedCall> {
        self.http.calls()
    }

    pub(crate) fn call_count(&self) -> usize {
        self.http.call_count()
    }

    pub(crate) async fn until_called(&self, times: usize) {
        eventually(&format!("called {times} times"), async || self.call_count() >= times).await;
    }

    pub(crate) fn webhook_ids(&self) -> Vec<String> {
        let id_of = |call: &ReceivedCall| call.header("webhook-id").expect("a webhook id").to_owned();
        self.calls().iter().map(id_of).collect()
    }
}

impl Desk {
    fn lock(&self) -> MutexGuard<'_, Script> {
        self.script.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn answer(self: Arc<Self>) -> String {
        if self.lock().is_held() {
            let mut is_released = self.is_released.subscribe();
            let _ = is_released.wait_for(|is_released| *is_released).await;
        }

        http_response(self.lock().next_status(), "ok")
    }
}

impl Script {
    fn is_held(&mut self) -> bool {
        self.open_calls += 1;
        self.most_open_calls = self.most_open_calls.max(self.open_calls);
        let is_held = self.calls_to_hold > 0;
        self.calls_to_hold = self.calls_to_hold.saturating_sub(1);
        is_held
    }

    fn next_status(&mut self) -> u16 {
        self.open_calls -= 1;
        self.last = self.statuses.pop_front().unwrap_or(self.last);
        self.last
    }
}
