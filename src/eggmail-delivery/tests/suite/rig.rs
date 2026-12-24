use std::collections::HashMap;
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use bytes::Bytes;
use eggmail_core::{
    Clock, EmailAddress, Jitter, MessageTracer, MtaLog, NullLog, SecretError, SecretProtector, SecretPurpose,
    SystemClock, ids,
};
use eggmail_delivery::{DeliveryEngine, DeliveryOptions, DeliveryServices, DkimSigners, PortOfHost, TlsPolicyTable};
use eggmail_dkim::{DkimResult, DkimVerifier, SigningKey, VerifierOptions, dns_record};
use eggmail_dns::{MxResolver, MxResolverOptions};
use eggmail_dsn::{BounceTokens, KeyRing};
use eggmail_policy::{
    DestinationThrottle, HealthKey, RetryOptions, RetrySchedule, RouteHealth, RouteHealthOptions, RoutePlanner,
    SendingLimits, SendingLimitsOptions, ThrottleOptions,
};
use eggmail_smtp_client::{ClientOptions, ConnectionPool, PoolLimits};
use eggmail_storage::options::SqliteOptions;
use eggmail_storage::records::{
    AcceptedMessage, AcceptedRecipient, ClaimedDelivery, DkimKey, Domain, DomainStatus, MessageEvent, MessageEventType,
    MessageSource, QueueStatistics,
};
use eggmail_storage::stores::config::ConfigStore;
use eggmail_storage::{Storage, StorageEnvironment, StorageOptions};
use eggmail_testkit::{PlainSecrets, StaticDns};
use eggmail_tls::reporting::TlsReportCollector;
use eggmail_tls::{OutboundTlsPolicies, TlsPreferences, TrustStore};
use rustls::RootCertStore;
use time::OffsetDateTime;
use uuid::Uuid;

pub(crate) use eggmail_testkit::{RELAY_USER, ReceivedMessage, RemoteOptions, RemoteServer};

pub(crate) const TENANT: Uuid = Uuid::from_u128(0xa000_0000_0000_7000_8000_0000_0000_0001);
pub(crate) const SENDER: &str = "sender@example.org";
pub(crate) const RECIPIENT: &str = "rcpt@dest.example";
pub(crate) const MX_HOST: &str = "mx.dest.example";
pub(crate) const MESSAGE: &str = "From: sender@example.org\r\nTo: rcpt@dest.example\r\nSubject: Hello\r\n\
    Message-ID: <t@example.org>\r\nDate: Mon, 12 Oct 2026 08:00:00 +0000\r\n\r\nplain body\r\n";
pub(crate) const MINUTE: Duration = Duration::from_secs(60);
pub(crate) const DAY: Duration = Duration::from_secs(86_400);

#[derive(Default)]
pub(crate) struct HostPorts(Mutex<HashMap<String, u16>>);

impl HostPorts {
    pub(crate) fn set(&self, host: &str, port: u16) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(host.to_owned(), port);
    }

    fn of(&self, host: &str) -> Option<u16> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).get(host).copied()
    }
}

pub(crate) struct RigOptions {
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) jitter: Jitter,
    pub(crate) client: ClientOptions,
    pub(crate) pool: PoolLimits,
    pub(crate) trust: TrustStore,
    pub(crate) throttle: ThrottleOptions,
    pub(crate) preferences: TlsPreferences,
    pub(crate) ports: Arc<HostPorts>,
    pub(crate) delivery: DeliveryOptions,
    pub(crate) remote: RemoteOptions,
    pub(crate) second_remote: RemoteOptions,
    pub(crate) dns: Arc<StaticDns>,
    pub(crate) mx: MxResolverOptions,
    pub(crate) has_direct_route: bool,
    pub(crate) limits: SendingLimitsOptions,
    pub(crate) bounce_tokens: Option<BounceTokens>,
    pub(crate) tls: OutboundTlsPolicies,
    pub(crate) tls_reports: Option<Arc<TlsReportCollector>>,
    pub(crate) secrets: Arc<dyn SecretProtector>,
    pub(crate) log: Arc<dyn MtaLog>,
    pub(crate) tracer: MessageTracer,
    pub(crate) storage: Option<Storage>,
}

impl Default for RigOptions {
    fn default() -> Self {
        Self {
            clock: Arc::new(SystemClock),
            jitter: Jitter::default(),
            client: ClientOptions { connect_timeout: Duration::from_secs(5), ..ClientOptions::default() },
            pool: PoolLimits::default(),
            trust: TrustStore::new(RootCertStore::empty()),
            throttle: ThrottleOptions::default(),
            preferences: TlsPreferences::default(),
            ports: Arc::default(),
            delivery: DeliveryOptions {
                owner: "test".to_owned(),
                idle_poll: Duration::from_millis(30),
                expiry_sweep_interval: Duration::from_millis(100),
                ..DeliveryOptions::new("egg.test")
            },
            remote: RemoteOptions::default(),
            second_remote: RemoteOptions::default(),
            dns: Arc::default(),
            mx: MxResolverOptions { exclude_special_addresses: false, ..MxResolverOptions::default() },
            has_direct_route: true,
            limits: SendingLimitsOptions::default(),
            bounce_tokens: None,
            tls: OutboundTlsPolicies::default(),
            tls_reports: None,
            secrets: Arc::new(PlainSecrets),
            log: Arc::new(NullLog),
            tracer: MessageTracer::disabled(),
            storage: None,
        }
    }
}

impl RigOptions {
    pub(crate) fn with_bounce_domain(domain: &str) -> (Self, BounceTokens) {
        let ring = KeyRing::new(&[(1, KeyRing::generate_key())], 1).expect("a key ring");
        let tokens = BounceTokens::new(Arc::new(ring));
        let options = Self::default();
        let delivery = DeliveryOptions { bounce_domain: Some(domain.to_owned()), ..options.delivery };
        (Self { delivery, bounce_tokens: Some(tokens.clone()), ..options }, tokens)
    }

    pub(crate) fn refreshing_every(interval: Duration) -> Self {
        let options = Self::default();
        let delivery = DeliveryOptions { config_refresh_interval: interval, ..options.delivery };
        Self { delivery, ..options }
    }
}

pub(crate) struct Mail {
    pub(crate) id: Uuid,
    pub(crate) tenant_id: Uuid,
    pub(crate) raw: Vec<u8>,
    pub(crate) from: String,
    pub(crate) to: Vec<String>,
    pub(crate) source: MessageSource,
    pub(crate) sending_domain: String,
    pub(crate) lifetime: Duration,
    pub(crate) has_utf8_headers: bool,
}

impl Mail {
    pub(crate) fn to(recipients: &[&str]) -> Self {
        Self {
            id: ids::new_id(),
            tenant_id: TENANT,
            raw: MESSAGE.as_bytes().to_vec(),
            from: SENDER.to_owned(),
            to: recipients.iter().map(|recipient| (*recipient).to_owned()).collect(),
            source: MessageSource::Smtp,
            sending_domain: "example.org".to_owned(),
            lifetime: 5 * DAY,
            has_utf8_headers: false,
        }
    }

    pub(crate) fn with_text(raw: &str, recipients: &[&str]) -> Self {
        Self { raw: raw.as_bytes().to_vec(), ..Self::to(recipients) }
    }
}

pub(crate) struct Rig {
    pub(crate) remote: RemoteServer,
    pub(crate) second_remote: RemoteServer,
    pub(crate) dns: Arc<StaticDns>,
    pub(crate) services: DeliveryServices,
    pub(crate) engine: Arc<DeliveryEngine>,
}

impl Rig {
    pub(crate) async fn start(options: RigOptions) -> Self {
        let rig = Self::prepare(options).await;
        rig.start_engine();
        rig
    }

    pub(crate) async fn prepare(options: RigOptions) -> Self {
        let remote = RemoteServer::start(MX_HOST, options.remote);
        let second_remote = RemoteServer::start("mx2.dual.example", options.second_remote);
        let dns = options.dns;
        dns.mx("dest.example", 10, MX_HOST).address(MX_HOST, "127.0.0.1");
        let clock = options.clock;
        let storage = match options.storage {
            Some(storage) => storage,
            None => open_storage_with(clock.clone()).await,
        };
        let health = RouteHealth::new(clock.clone(), RouteHealthOptions::default()).expect("valid options");
        if !options.has_direct_route {
            for _ in 0..RouteHealthOptions::default().failures_until_open {
                health.report_failure(&HealthKey::route("direct"));
            }
        }

        let client = ClientOptions { host_name: "egg.test".to_owned(), ..options.client };
        let services = DeliveryServices {
            clock: clock.clone(),
            mx: Arc::new(MxResolver::new(dns.clone(), options.mx).expect("valid options")),
            tls: Arc::new(options.tls),
            tls_policies: Arc::new(TlsPolicyTable::new(options.preferences)),
            pool: ConnectionPool::start(client, options.pool, options.trust, clock.clone()),
            routes: Arc::new(RoutePlanner::new(health)),
            throttle: DestinationThrottle::new(clock.clone(), options.throttle).expect("valid options"),
            limits: SendingLimits::new(clock.clone(), options.limits),
            retry: Arc::new(
                RetrySchedule::new(RetryOptions::default(), options.jitter.clone()).expect("valid options"),
            ),
            dkim: Arc::new(DkimSigners::new(
                storage.config.clone(),
                options.secrets.clone(),
                clock,
                DkimSigners::DEFAULT_REMEMBERED_FOR,
            )),
            storage: Arc::new(storage),
            secrets: options.secrets,
            bounce_tokens: options.bounce_tokens,
            tls_reports: options.tls_reports,
            log: options.log,
            tracer: options.tracer,
            jitter: options.jitter,
        };
        let (port, second_port, closed_port) = (remote.mx_port(), second_remote.mx_port(), closed_port());
        let ports = options.ports;
        let port_of = move |host: &str| match (ports.of(host), host.split('.').next()) {
            (Some(port), _) => port,
            (None, _) if !options.has_direct_route => closed_port,
            (None, Some("mx2")) => second_port,
            (None, Some("down")) => closed_port,
            (None, _) => port,
        };
        let delivery = DeliveryOptions { remote_port: PortOfHost::new(port_of), ..options.delivery };
        let engine = DeliveryEngine::new(services.clone(), delivery).expect("valid options");
        Self { remote, second_remote, dns, services, engine }
    }

    pub(crate) fn start_engine(&self) {
        let engine = Arc::clone(&self.engine);
        tokio::spawn(async move { engine.run(std::future::pending()).await });
    }

    pub(crate) fn now(&self) -> OffsetDateTime {
        self.services.clock.now()
    }

    pub(crate) fn storage(&self) -> &Storage {
        &self.services.storage
    }

    pub(crate) fn config(&self) -> &ConfigStore {
        &self.services.storage.config
    }

    pub(crate) fn route_bounces_to_the_remote(&self) {
        self.dns.mx("example.org", 10, "mx.example.org").address("mx.example.org", "127.0.0.1");
    }

    pub(crate) fn add_hosts(&self, domain: &str, hosts: &[(u16, &str)]) {
        for (preference, host) in hosts {
            self.dns.mx(domain, *preference, host).address(host, "127.0.0.1");
        }
    }

    pub(crate) async fn send_to(&self, recipients: &[&str]) -> Uuid {
        self.send(Mail::to(recipients)).await
    }

    pub(crate) async fn send(&self, mail: Mail) -> Uuid {
        let now = self.now();
        let address = |text: &str| EmailAddress::parse(text, true).expect("an address");
        let accepted = AcceptedMessage {
            message_id: mail.id,
            tenant_id: mail.tenant_id,
            source: mail.source,
            envelope_from: if mail.from.is_empty() { EmailAddress::null() } else { address(&mail.from) },
            recipients: mail
                .to
                .iter()
                .map(|to| AcceptedRecipient { delivery_id: ids::new_id_at(now), address: address(to) })
                .collect(),
            raw: Bytes::from(mail.raw),
            received_at: now,
            expires_at: now + mail.lifetime,
            idempotency: None,
            remote_address: None,
            authenticated: None,
            headers_utf8: mail.has_utf8_headers,
            content: None,
            retain_raw: false,
            sending_domain: Some(mail.sending_domain),
            sending_domain_id: None,
            message_id_header: None,
            tags: Vec::new(),
        };
        let result = self.storage().queue.accept(accepted).await.expect("the message is accepted");
        assert!(result.is_accepted());
        self.engine.wake();
        mail.id
    }

    pub(crate) async fn events(&self, message_id: Uuid) -> Vec<MessageEvent> {
        self.storage().history.events(TENANT, message_id).await.expect("the history is readable")
    }

    pub(crate) async fn has_event(&self, message_id: Uuid, event_type: MessageEventType) -> bool {
        self.events(message_id).await.iter().any(|event| event.event_type == event_type)
    }

    pub(crate) async fn wait_for(
        &self,
        message_id: Uuid,
        event_type: MessageEventType,
        count: usize,
    ) -> Vec<MessageEvent> {
        let events_of_type = async || {
            let mut events = self.events(message_id).await;
            events.retain(|event| event.event_type == event_type);
            events
        };
        eventually(event_type.name(), async || events_of_type().await.len() >= count).await;
        events_of_type().await
    }

    pub(crate) async fn event(&self, message_id: Uuid, event_type: MessageEventType) -> MessageEvent {
        let mut events = self.wait_for(message_id, event_type, 1).await;
        assert_eq!(events.len(), 1, "{events:?}");
        events.remove(0)
    }

    pub(crate) async fn deliver_to(&self, recipients: &[&str]) -> MessageEvent {
        let message_id = self.send_to(recipients).await;
        self.event(message_id, MessageEventType::Delivered).await
    }

    pub(crate) async fn queue(&self) -> QueueStatistics {
        self.storage().queue.statistics().await.expect("the queue is readable")
    }

    pub(crate) async fn waiting(&self) -> i64 {
        let QueueStatistics { queued, leased, deferred, .. } = self.queue().await;
        queued + leased + deferred
    }

    pub(crate) async fn until_held(&self) {
        let is_held = async || {
            let QueueStatistics { queued, leased, oldest_due_at, .. } = self.queue().await;
            let is_postponed = oldest_due_at.is_some_and(|due_at| due_at > self.now());
            (queued, leased) == (1, 0) && is_postponed
        };
        eventually("held", is_held).await;
    }

    pub(crate) async fn until_config_is_reloaded(&self) {
        let before = self.engine.config_refresh_count();
        eventually("reloaded", async || self.engine.config_refresh_count() >= before + 2).await;
    }

    pub(crate) async fn claimable_in(&self, wait: Duration) -> Vec<ClaimedDelivery> {
        let at = self.now() + wait;
        self.storage().queue.claim("probe", 100, at, MINUTE).await.expect("the queue is readable")
    }

    pub(crate) async fn is_suppressed(&self, address: &str) -> bool {
        self.config().is_suppressed(TENANT, address).await.expect("the suppressions are readable")
    }

    pub(crate) async fn publish_signing_key(&self, name: &str) {
        let key = add_signing_key(self.config(), &domain(name)).await;
        let record = dns_record::value(&key.public_key_base64);
        self.dns.txt(&dns_record::name(name, &key.selector), &record);
    }

    pub(crate) async fn verified_signatures(&self, message: &[u8]) -> Vec<DkimResult> {
        let verifier = DkimVerifier::new(self.dns.clone(), Arc::new(SystemClock), VerifierOptions::default());
        verifier.verify(message).await
    }
}

fn closed_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a free port");
    listener.local_addr().expect("a bound address").port()
}

pub(crate) async fn open_storage() -> Storage {
    open_storage_with(Arc::new(SystemClock)).await
}

async fn open_storage_with(clock: Arc<dyn Clock>) -> Storage {
    let environment = StorageEnvironment { clock, ..StorageEnvironment::default() };
    Storage::open_in_memory(StorageOptions::default(), environment).await.expect("storage opens")
}

pub(crate) async fn open_storage_in(directory: &Path) -> Storage {
    let sqlite = SqliteOptions { data_directory: directory.to_owned(), ..SqliteOptions::default() };
    let options = StorageOptions { sqlite, ..StorageOptions::default() };
    Storage::open(options, StorageEnvironment::default()).await.expect("storage opens")
}

pub(crate) struct BreakableTable {
    connection: rusqlite::Connection,
    table: &'static str,
}

impl BreakableTable {
    pub(crate) fn of(directory: &Path, file: &str, table: &'static str) -> Self {
        let connection = rusqlite::Connection::open(directory.join(file)).expect("the file opens");
        Self { connection, table }
    }

    pub(crate) fn hide(&self) {
        let Self { connection, table } = self;
        connection.execute_batch(&format!("ALTER TABLE {table} RENAME TO hidden_{table}")).expect("hidden");
    }

    pub(crate) fn restore(&self) {
        let Self { connection, table } = self;
        connection.execute_batch(&format!("ALTER TABLE hidden_{table} RENAME TO {table}")).expect("restored");
    }
}

pub(crate) fn domain(name: &str) -> Domain {
    Domain {
        id: ids::new_id(),
        tenant_id: TENANT,
        name: name.to_owned(),
        status: DomainStatus::Verified,
        return_path_host: None,
        return_path_verified: false,
        created_at: OffsetDateTime::now_utc(),
        last_checked_at: None,
        next_check_at: None,
        consecutive_failures: 0,
        temporary_failure_since: None,
        sending_paused: false,
        last_error: None,
    }
}

pub(crate) async fn add_signing_key(config: &ConfigStore, domain: &Domain) -> DkimKey {
    let signing_key = SigningKey::generate().expect("a signing key");
    let encoded = signing_key.to_der().expect("an encoded key");
    let key = DkimKey {
        id: ids::new_id(),
        domain_id: domain.id,
        selector: "egg1".to_owned(),
        private_key_protected: PlainSecrets.protect(&encoded, SecretPurpose::DkimKey).expect("a protected key"),
        public_key_base64: signing_key.public_key_base64().expect("a public key"),
        created_at: OffsetDateTime::now_utc(),
        active: true,
        retired_at: None,
    };
    add_key(config, domain, &key).await;
    key
}

pub(crate) async fn add_key(config: &ConfigStore, domain: &Domain, key: &DkimKey) {
    config.upsert_domain(domain).await.expect("the domain is saved");
    config.add_dkim_key(key).await.expect("the key is saved");
}

#[derive(Default)]
pub(crate) struct RepairableSecrets {
    is_repaired: AtomicBool,
    calls: AtomicUsize,
}

impl RepairableSecrets {
    pub(crate) fn repair(&self) {
        self.is_repaired.store(true, Ordering::SeqCst);
    }

    pub(crate) fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

impl SecretProtector for RepairableSecrets {
    fn protect(&self, plaintext: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        PlainSecrets.protect(plaintext, purpose)
    }

    fn unprotect(&self, protected: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if self.is_repaired.load(Ordering::SeqCst) {
            PlainSecrets.unprotect(protected, purpose)
        } else {
            Err(SecretError::UnknownKey)
        }
    }
}

pub(crate) async fn eventually(description: &str, mut is_met: impl AsyncFnMut() -> bool) {
    for _ in 0..1500 {
        if is_met().await {
            return;
        }

        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    panic!("still not: {description}");
}
