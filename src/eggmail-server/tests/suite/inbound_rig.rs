use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use eggmail_auth::arc::{ArcChainResult, ArcSealer, ArcSealerOptions, ArcValidator, ArcValidatorOptions, SealOutcome};
use eggmail_core::{BoxFuture, ids};
use eggmail_dkim::{DkimSigner, SignerOptions, SigningKey, dns_record};
use eggmail_dns::{DnsError, DnsResolver, DnsResponse, RecordType};
use eggmail_dsn::{BounceTokens, ForwardHopMarker, KeyRing, SenderRewriter};
use eggmail_server::bounces::{BounceAddresses, BounceMailbox, BounceProcessor};
use eggmail_server::change_signal::ChangeSignal;
use eggmail_server::dmarc_reports::DmarcObserver;
use eggmail_server::gateway::Gateway;
use eggmail_server::inbound::configuration::InboundConfiguration;
use eggmail_server::inbound::options::InboundReceiveOptions;
use eggmail_server::inbound::rate_limiter::{InboundRateLimiter, MAX_ENTRIES};
use eggmail_server::inbound::receiver::{InboundReceiver, InboundServices};
use eggmail_server::ingest::listeners::listener_options;
use eggmail_server::ingest::{Ingest, IngestServices};
use eggmail_server::platform_events::PlatformEvents;
use eggmail_server::protection::virus_scan::VirusScanner;
use eggmail_server::security::auth_throttle::{AuthThrottle, AuthThrottleOptions};
use eggmail_server::spam_filter::SpamFilter;
use eggmail_smtp_protocol::Reply;
use eggmail_smtp_server::{ListenerMode, ListenerOptions, ListenerRole, MailGate, ServerOptions, SmtpServer};
use eggmail_storage::records::{
    Domain, DomainStatus, InboundActionKind, InboundDmarcAction, InboundDomainSettings, InboundMatchKind,
    InboundMessage, InboundMessageQuery, InboundRoute, InboundWebhookFormat, StoredBody, Tenant,
};
use eggmail_testkit::{LocalhostTls, PlainSecrets, RawSmtpClient, StaticDns};
use uuid::Uuid;

use crate::delivery_rig::DeliveryParts;
use crate::gateway_rig::gateway_on;
use crate::intake_rig::{BOUNCE_DOMAIN, domain_of, key_ring, mail_submission, send, submitter};
use crate::settings_rig::valid;
use crate::stores::{START, TestStore, only};

pub(crate) const HOST: &str = "mx.egg.test";
pub(crate) const CLIENT: &str = "203.0.113.9";
pub(crate) const SENDER: &str = "bob@sender.test";
pub(crate) const SUPPORT: &str = "support@example.org";
pub(crate) const ANYONE: &str = "anyone@example.net";

const MAX_AGE_DAYS: u16 = 21;
const RETENTION_DAYS: i64 = 30;
const MAX_RETENTION_DAYS: i64 = 365;

#[derive(Default)]
pub(crate) struct InboundSetup {
    pub(crate) settings: Vec<(&'static str, &'static str)>,
    pub(crate) hangs_for: Option<fn(&str) -> bool>,
    pub(crate) max_memory: Option<u64>,
    pub(crate) offers_tls: bool,
    pub(crate) has_no_bounce_domain: bool,
    pub(crate) is_not_loaded: bool,
    pub(crate) spam_filter: Option<Arc<SpamFilter>>,
    pub(crate) scanner: Option<Arc<VirusScanner>>,
    pub(crate) dmarc_observer: Option<Arc<DmarcObserver>>,
    pub(crate) tells_the_platform: bool,
}

pub(crate) struct InboundRig {
    pub(crate) store: TestStore,
    pub(crate) dns: Arc<StaticDns>,
    pub(crate) acme: Tenant,
    pub(crate) globex: Tenant,
    pub(crate) example_org: Domain,
    pub(crate) example_net: Domain,
    pub(crate) pending: Domain,
    pub(crate) forward_route: Uuid,
    pub(crate) tokens: BounceTokens,
    pub(crate) rewriter: SenderRewriter,
    pub(crate) hop_marker: ForwardHopMarker,
    pub(crate) changes: Arc<ChangeSignal>,
    pub(crate) configuration: Arc<InboundConfiguration>,
    pub(crate) wakes: Arc<AtomicUsize>,
    pub(crate) door: Door,
    parts: Parts,
}

struct Parts {
    resolver: Arc<dyn DnsResolver>,
    bounces: Arc<BounceMailbox>,
    rate_limiter: Arc<InboundRateLimiter>,
    options: Arc<InboundReceiveOptions>,
    listener: ListenerOptions,
    ring: Arc<KeyRing>,
    spam_filter: Option<Arc<SpamFilter>>,
    scanner: Option<Arc<VirusScanner>>,
    dmarc_observer: Option<Arc<DmarcObserver>>,
    company_changes: Arc<ChangeSignal>,
    tells_the_platform: bool,
    gateway: Arc<Gateway>,
}

pub(crate) struct Door {
    server: SmtpServer,
    pub(crate) receiver: Arc<InboundReceiver>,
}

struct HangingDns {
    answers: Arc<StaticDns>,
    hangs_for: fn(&str) -> bool,
}

impl DnsResolver for HangingDns {
    fn query<'a>(&'a self, name: &'a str, record_type: RecordType) -> BoxFuture<'a, Result<DnsResponse, DnsError>> {
        Box::pin(async move {
            if (self.hangs_for)(name) {
                std::future::pending::<()>().await;
            }

            self.answers.query(name, record_type).await
        })
    }
}

pub(crate) struct RouteTo<'a> {
    pub(crate) order: i64,
    pub(crate) match_kind: InboundMatchKind,
    pub(crate) local_part: Option<&'a str>,
    pub(crate) action_kind: InboundActionKind,
}

pub(crate) fn route(tenant: &Tenant, domain: &Domain, to: RouteTo<'_>) -> InboundRoute {
    let is_forward = to.action_kind == InboundActionKind::Forward;
    InboundRoute {
        id: ids::new_id(),
        tenant_id: tenant.id,
        domain_id: domain.id,
        name: format!("route {}", to.order),
        order: to.order,
        enabled: true,
        match_kind: to.match_kind,
        local_part: to.local_part.map(str::to_owned),
        plus_addressing: false,
        action_kind: to.action_kind,
        webhook_endpoint_id: None,
        webhook_format: InboundWebhookFormat::Json,
        forward_to: if is_forward { vec!["archive@elsewhere.test".to_owned()] } else { Vec::new() },
        created_at: START,
        updated_at: START,
    }
}

fn to_address(order: i64, local_part: &str, action_kind: InboundActionKind) -> RouteTo<'_> {
    RouteTo { order, match_kind: InboundMatchKind::Address, local_part: Some(local_part), action_kind }
}

pub(crate) fn everything_stored(order: i64) -> RouteTo<'static> {
    RouteTo { order, match_kind: InboundMatchKind::CatchAll, local_part: None, action_kind: InboundActionKind::Store }
}

pub(crate) fn stored_address(order: i64, local_part: &str) -> RouteTo<'_> {
    to_address(order, local_part, InboundActionKind::Store)
}

impl TestStore {
    pub(crate) async fn receive_at(&self, domain: &Domain, change: impl FnOnce(&mut InboundDomainSettings)) {
        let mut settings = InboundDomainSettings {
            enabled: true,
            ..InboundDomainSettings::disabled(domain.id, domain.tenant_id, self.now())
        };
        change(&mut settings);
        self.config.upsert_inbound_settings(&settings).await.expect("the inbound settings are saved");
    }

    pub(crate) async fn add_route(&self, route: InboundRoute) -> Uuid {
        self.config.upsert_inbound_route(&route).await.expect("the route is saved");
        route.id
    }

    pub(crate) async fn received(&self, tenant: &Tenant) -> Vec<InboundMessage> {
        let query = InboundMessageQuery::of_tenant(tenant.id);
        self.inbound.search(&query).await.expect("the inbound messages are readable").items
    }

    pub(crate) async fn everything_received(&self, tenant: &Tenant) -> Vec<InboundMessage> {
        let mut query = InboundMessageQuery { limit: 200, ..InboundMessageQuery::of_tenant(tenant.id) };
        let mut messages = Vec::new();
        loop {
            let page = self.inbound.search(&query).await.expect("the inbound messages are readable");
            messages.extend(page.items);
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                return messages;
            }
        }
    }

    pub(crate) async fn received_by(&self, tenant: &Tenant, recipient: &str) -> InboundMessage {
        let received = self.received(tenant).await;
        only(received.into_iter().filter(|message| message.envelope_to == recipient).collect())
    }

    pub(crate) async fn received_raw(&self, message: &InboundMessage) -> String {
        let raw = self.inbound.raw(message.tenant_id, message.id).await.expect("the body is readable");
        match raw.expect("the body is kept") {
            StoredBody::Inline(raw) => String::from_utf8(raw.to_vec()).expect("the message is UTF-8"),
            other @ StoredBody::InObjectStorage { .. } => panic!("the body is not in the database: {other:?}"),
        }
    }
}

impl InboundRig {
    pub(crate) async fn start(store: TestStore) -> Self {
        Self::start_with(store, InboundSetup::default()).await
    }

    pub(crate) async fn start_with_settings(store: TestStore, settings: &[(&'static str, &'static str)]) -> Self {
        Self::start_with(store, InboundSetup { settings: settings.to_vec(), ..InboundSetup::default() }).await
    }

    pub(crate) async fn start_with(store: TestStore, setup: InboundSetup) -> Self {
        let acme = store.add_tenant("Acme", START, true).await;
        let globex = store.add_tenant("Globex", START, true).await;
        let suspended = store.add_tenant("Suspended", START, false).await;
        let example_org = store.add_domain(&acme, "example.org", DomainStatus::Verified).await;
        let example_net = store.add_domain(&globex, "example.net", DomainStatus::Verified).await;
        let pending = store.add_domain(&acme, "pending.example", DomainStatus::Pending).await;
        let of_suspended = store.add_domain(&suspended, "suspended.example", DomainStatus::Verified).await;
        store.add_domain(&acme, "registered-only.example", DomainStatus::Verified).await;
        let dedicated = Domain {
            return_path_host: Some("bounce.dedicated.example".to_owned()),
            return_path_verified: true,
            ..domain_of(&acme, "dedicated.example", DomainStatus::Verified)
        };
        store.save_domain(dedicated).await;
        for domain in [&example_org, &example_net, &pending, &of_suspended] {
            store.receive_at(domain, |_| {}).await;
        }

        store.add_route(route(&acme, &example_org, stored_address(10, "support"))).await;
        let billing = RouteTo {
            match_kind: InboundMatchKind::Wildcard,
            ..to_address(20, "billing-*", InboundActionKind::Forward)
        };
        let forward_route = store.add_route(route(&acme, &example_org, billing)).await;
        store.add_route(route(&acme, &example_org, to_address(30, "old", InboundActionKind::Discard))).await;
        store.add_route(route(&globex, &example_net, everything_stored(10))).await;
        store.add_route(route(&acme, &pending, everything_stored(10))).await;
        store.add_route(route(&suspended, &of_suspended, everything_stored(10))).await;

        let dns = Arc::new(StaticDns::default());
        let changes = Arc::new(ChangeSignal::default());
        let parts = Parts::new(&store, &dns, &setup);
        let configuration = Arc::new(InboundConfiguration::new(
            store.config.clone(),
            store.clock.clone(),
            store.log.clone(),
            Arc::clone(&changes),
            Arc::clone(&parts.options),
        ));
        if !setup.is_not_loaded {
            configuration.refresh().await.expect("the configuration is loaded");
        }

        let wakes = Arc::new(AtomicUsize::new(0));
        let door = parts.open_door(&store, &configuration, &wakes, CLIENT);
        Self {
            tokens: BounceTokens::new(Arc::clone(&parts.ring)),
            rewriter: parts.rewriter(),
            hop_marker: ForwardHopMarker::new(Arc::clone(&parts.ring)),
            store,
            dns,
            acme,
            globex,
            example_org,
            example_net,
            pending,
            forward_route,
            changes,
            configuration,
            wakes,
            door,
            parts,
        }
    }

    pub(crate) fn door_for(&self, client: &str) -> Door {
        self.parts.open_door(&self.store, &self.configuration, &self.wakes, client)
    }

    pub(crate) async fn connect(&self) -> RawSmtpClient {
        self.door.connect("mail.sender.test").await
    }

    pub(crate) async fn deliver(&self, sender: &str, recipient: &str, message: &str) -> Reply {
        send(&mut self.connect().await, sender, &[recipient], message).await
    }

    pub(crate) async fn deliver_to_support(&self, message: &str) -> Reply {
        self.deliver(SENDER, SUPPORT, message).await
    }

    pub(crate) fn gateway(&self) -> &Gateway {
        &self.parts.gateway
    }

    pub(crate) async fn refresh(&self) {
        self.parts.company_changes.note();
        self.configuration.refresh().await.expect("the configuration is loaded");
    }

    pub(crate) async fn act_on_dmarc(&self, domain: &Domain, action: InboundDmarcAction) {
        self.store.receive_at(domain, |settings| settings.dmarc_action = action).await;
        self.refresh().await;
    }

    pub(crate) fn publish_spf(&self, domain: &str, allows_the_client: bool) {
        let address = if allows_the_client { CLIENT } else { "198.51.100.1" };
        self.dns.txt(domain, &format!("v=spf1 ip4:{address} -all"));
    }

    pub(crate) fn publish_dmarc(&self, domain: &str, policy: &str) {
        self.dns.txt(&format!("_dmarc.{domain}"), &format!("v=DMARC1; p={policy}"));
    }

    pub(crate) fn dkim_sign(&self, message: &str, domain: &str, selector: &str) -> String {
        dkim_signed(message, domain, selector, &self.dns, &self.store)
    }

    pub(crate) async fn arc_seal(&self, message: &str, sealer: &str, results: &str) -> String {
        let key = publish_key(&self.dns, sealer, "arc1");
        let options = ArcSealerOptions::new(sealer, "arc1");
        let arc_sealer = ArcSealer::new(options, key, self.store.clock.clone()).expect("usable options");
        let validator = ArcValidator::new(self.dns.clone(), ArcValidatorOptions::default());
        let chain: ArcChainResult = validator.validate(message.as_bytes()).await;
        let results = format!("{sealer}; {results}").parse().expect("readable results");
        match arc_sealer.seal(message.as_bytes(), &results, &chain) {
            Ok(SealOutcome::Sealed { headers, .. }) => format!("{}{message}", text(headers)),
            other => panic!("the message is not sealed: {other:?}"),
        }
    }

    pub(crate) fn bounce_address(&self) -> String {
        self.bounce_address_at(BOUNCE_DOMAIN)
    }

    pub(crate) fn bounce_address_at(&self, host: &str) -> String {
        self.tokens.address(self.acme.id, self.example_org.id, host, self.store.now(), None)
    }

    pub(crate) async fn received_by_acme(&self) -> InboundMessage {
        only(self.store.received(&self.acme).await)
    }

    pub(crate) async fn received_by_globex(&self) -> InboundMessage {
        only(self.store.received(&self.globex).await)
    }

    pub(crate) async fn headers_of(&self, message: &InboundMessage) -> String {
        let raw = self.store.received_raw(message).await;
        raw.split("\r\n\r\n").next().expect("a header section").to_owned()
    }

    pub(crate) async fn has_received_nothing(&self) -> bool {
        self.store.received(&self.acme).await.is_empty() && self.store.received(&self.globex).await.is_empty()
    }
}

impl Parts {
    fn new(store: &TestStore, dns: &Arc<StaticDns>, setup: &InboundSetup) -> Self {
        let mut values = vec![("Inbound:Enabled", "true"), ("Hostname", HOST)];
        values.extend(&setup.settings);
        let settings = valid(&values);
        let options = InboundReceiveOptions::of_settings(
            &settings.inbound,
            HOST,
            settings.smtp.max_message_size,
            RETENTION_DAYS,
            MAX_RETENTION_DAYS,
        );
        let listener = listener_options(&settings).into_iter().find(|listener| listener.role == ListenerRole::Inbound);
        let listener = listener.expect("a listener for inbound mail");
        let ring = key_ring();
        let tokens = BounceTokens::new(Arc::clone(&ring));
        let bounces = BounceMailbox {
            addresses: BounceAddresses::new(
                (!setup.has_no_bounce_domain).then_some(BOUNCE_DOMAIN),
                tokens.clone(),
                store.config.clone(),
                store.clock.clone(),
            ),
            processor: BounceProcessor::new(tokens, Arc::clone(&store.storage), store.clock.clone(), store.log.clone()),
        };
        let resolver: Arc<dyn DnsResolver> = match setup.hangs_for {
            Some(hangs_for) => Arc::new(HangingDns { answers: Arc::clone(dns), hangs_for }),
            None => dns.clone(),
        };
        Self {
            resolver,
            bounces: Arc::new(bounces),
            rate_limiter: Arc::new(InboundRateLimiter::new(store.clock.clone(), MAX_ENTRIES)),
            options: Arc::new(options),
            listener: ListenerOptions {
                address: IpAddr::V4(Ipv4Addr::LOCALHOST),
                port: 0,
                mode: if setup.offers_tls { ListenerMode::StartTls } else { ListenerMode::Plain },
                max_memory: setup.max_memory.or(listener.max_memory),
                ..listener
            },
            ring,
            spam_filter: setup.spam_filter.clone(),
            scanner: setup.scanner.clone(),
            dmarc_observer: setup.dmarc_observer.clone(),
            company_changes: Arc::default(),
            tells_the_platform: setup.tells_the_platform,
            gateway: gateway_on(store, &settings.gateway, Arc::new(PlainSecrets), MailGate::default(), Arc::new(|| {})),
        }
    }

    fn rewriter(&self) -> SenderRewriter {
        SenderRewriter::new(Arc::clone(&self.ring), MAX_AGE_DAYS).expect("a usable age")
    }

    fn open_door(
        &self,
        store: &TestStore,
        configuration: &Arc<InboundConfiguration>,
        wakes: &Arc<AtomicUsize>,
        client: &str,
    ) -> Door {
        let counted = Arc::clone(wakes);
        let (clock, log) = (store.clock.clone(), store.log.clone());
        let platform = PlatformEvents::new(&store.storage, clock, log, self.tells_the_platform);
        let mailboxes = store.mailbox_delivery(DeliveryParts {
            protection: store.protection(self.scanner.clone(), &self.company_changes),
            ..DeliveryParts::of(store, platform)
        });
        let services = InboundServices {
            storage: Arc::clone(&store.storage),
            configuration: Arc::clone(configuration),
            rate_limiter: Arc::clone(&self.rate_limiter),
            dns: Arc::clone(&self.resolver),
            bounces: Arc::clone(&self.bounces),
            rewriter: self.rewriter(),
            hop_marker: ForwardHopMarker::new(Arc::clone(&self.ring)),
            clock: store.clock.clone(),
            log: store.log.clone(),
            wake_actions: Arc::new(move || {
                counted.fetch_add(1, Ordering::Relaxed);
            }),
            mailboxes,
            spam_filter: self.spam_filter.clone(),
            dmarc_observer: self.dmarc_observer.clone(),
            gateway: Arc::clone(&self.gateway),
            assumed_client: Some(client.parse().expect("an IP address")),
        };
        let receiver = Arc::new(InboundReceiver::new(services, Arc::clone(&self.options)));
        let throttle = AuthThrottle::new(store.clock.clone(), store.log.clone(), AuthThrottleOptions::default(), None);
        let submitter = Arc::new(submitter(store));
        let ingest = IngestServices {
            config: store.config.clone(),
            mail: mail_submission(store, Arc::clone(&submitter), Arc::new(|| {})),
            submitter,
            throttle: Arc::new(throttle),
            bounces: Arc::clone(&self.bounces),
            gateway: Arc::clone(&self.gateway),
            max_recipients: 100,
            wake_delivery: Arc::new(|| {}),
            log: store.log.clone(),
        };
        let options = ServerOptions {
            host_name: HOST.to_owned(),
            auth_failure_delay: Duration::ZERO,
            certificates: Some(LocalhostTls::shared().server_certificates()),
            listeners: vec![self.listener.clone()],
            ..ServerOptions::default()
        };
        let service = Ingest::new(ingest, Some(Arc::clone(&receiver)));
        let server = SmtpServer::start(options, service, store.clock.clone(), store.log.clone());
        Door { server: server.unwrap_or_else(|error| panic!("the server starts: {error:?}")), receiver }
    }
}

impl Door {
    pub(crate) async fn connect(&self, helo: &str) -> RawSmtpClient {
        let mut client = self.connect_silently().await;
        client.command(&format!("EHLO {helo}"), 250).await;
        client
    }

    pub(crate) fn address(&self) -> SocketAddr {
        self.server.addresses().map(|(_, address)| address).next().expect("a listener")
    }

    pub(crate) async fn connect_silently(&self) -> RawSmtpClient {
        let mut client = RawSmtpClient::connect(self.address()).await;
        client.expect(220).await;
        client
    }
}

fn publish_key(dns: &StaticDns, domain: &str, selector: &str) -> SigningKey {
    let key = SigningKey::generate().expect("a key can be made");
    let public_key = key.public_key_base64().expect("a public key");
    dns.txt(&dns_record::name(domain, selector), &dns_record::value(&public_key));
    key
}

pub(crate) fn dkim_signed(message: &str, domain: &str, selector: &str, dns: &StaticDns, store: &TestStore) -> String {
    let key = publish_key(dns, domain, selector);
    let signer = DkimSigner::new(SignerOptions::new(domain, selector), key, store.clock.clone());
    let signature = signer.expect("usable options").signature_of(message.as_bytes()).expect("the message is signed");
    format!("{}{message}", text(signature))
}

pub(crate) struct Mail<'a> {
    pub(crate) from: &'a str,
    pub(crate) subject: &'a str,
    pub(crate) body: &'a str,
    pub(crate) more_headers: &'a str,
}

impl Default for Mail<'_> {
    fn default() -> Self {
        Self { from: "Bob <bob@sender.test>", subject: "Hello", body: "Hi there.", more_headers: "" }
    }
}

impl Mail<'_> {
    pub(crate) fn text(&self) -> String {
        let Self { from, subject, body, more_headers } = self;
        format!(
            "From: {from}\r\nTo: support@example.org\r\nSubject: {subject}\r\n\
             Date: Fri, 16 Oct 2026 12:00:00 +0000\r\nMessage-ID: <{}@sender.test>\r\n{more_headers}\r\n{body}\r\n",
            ids::compact(ids::new_id())
        )
    }
}

pub(crate) fn mail() -> String {
    Mail::default().text()
}

pub(crate) fn mail_from(from: &str) -> String {
    Mail { from, ..Mail::default() }.text()
}

pub(crate) fn mail_with(more_headers: &str) -> String {
    Mail { more_headers, ..Mail::default() }.text()
}

pub(crate) fn mail_of(body_size: usize) -> String {
    Mail { body: &"x".repeat(body_size), ..Mail::default() }.text()
}

#[track_caller]
pub(crate) fn is_answered(reply: &Reply, code: u16, enhanced_code: &str) {
    assert_eq!((reply.code(), reply.enhanced_code()), (code, Some(enhanced_code)), "{reply}");
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("header fields are ASCII")
}
