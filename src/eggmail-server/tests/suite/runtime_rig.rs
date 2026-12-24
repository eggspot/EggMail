use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use eggmail_core::message_trace::MessageTracer;
use eggmail_core::{SecretProtector as _, SecretPurpose, ids};
use eggmail_delivery::PortOfHost;
use eggmail_dns::names::tlsa_name;
use eggmail_http_client::{HttpClient, HttpClientOptions};
use eggmail_server::network::Network;
use eggmail_server::runtime::services::RunningServices;
use eggmail_server::runtime::{Runtime, RuntimeParts};
use eggmail_server::security::passwords;
use eggmail_server::startup::gate::StartMode;
use eggmail_server::submission::Submission;
use eggmail_server::tls::material::pem_of;
use eggmail_server::webhook_networks;
use eggmail_smtp_protocol::{PlainCredentials, Reply};
use eggmail_storage::records::{
    Domain, DomainStatus, MessageEvent, MessageEventType, MessageQuery, MessageSummary, QueueStatistics, Setting,
    SmtpCredential, StatCounter, StatPeriod, Tenant, WebhookEndpoint,
};
use eggmail_testkit::{
    LocalhostTls, PlainSecrets, Random, RawSmtpClient, ReceivedMessage, RemoteOptions, RemoteServer, ScriptedHttps,
    StaticDns, TcpProxy, https_response,
};
use rustls::RootCertStore;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::action_rig::eventually;
use crate::certificate_samples::key_pem;
use crate::intake_rig::{BOUNCE_DOMAIN, accepted, address, domain_of, send, submission};
use crate::settings_rig::loaded;
use crate::stores::{DAY, START, TestStore};

pub(crate) const SENDER: &str = "news@example.org";
pub(crate) const RECIPIENT: &str = "rcpt@dest.example";
pub(crate) const SUBMITTER: &str = "acme-user";
pub(crate) const SUBMITTER_PASSWORD: &str = "s3cret-pass";
pub(crate) const WEBHOOK_SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
const MX_HOST: &str = "mx.dest.example";
const DOMAINS_OF_THE_REMOTE: [&str; 5] =
    ["dest.example", "dest1.example", "dest2.example", "dest3.example", "example.org"];
const QUIET_LOOKS: usize = 3;

const FAST_SERVER: [(&str, &str); 23] = [
    ("Hostname", "egg.test"),
    ("Smtp:Listeners:submission:Port", "0"),
    ("Smtp:Listeners:submission:BindAddress", "127.0.0.1"),
    ("Smtp:Listeners:submissions:Port", "0"),
    ("Smtp:Listeners:submissions:BindAddress", "127.0.0.1"),
    ("Smtp:Listeners:alternate:Port", "0"),
    ("Smtp:Listeners:alternate:BindAddress", "127.0.0.1"),
    ("Smtp:Listeners:bounce:Port", "0"),
    ("Smtp:Listeners:bounce:BindAddress", "127.0.0.1"),
    ("Imap:Port", "0"),
    ("Imap:BindAddress", "127.0.0.1"),
    ("Delivery:BounceDomain", BOUNCE_DOMAIN),
    ("Delivery:AllowPrivateMxAddresses", "true"),
    ("Delivery:PollInterval", "00:00:00.030"),
    ("Delivery:Throttle:MaxConnections", "16"),
    ("Delivery:Throttle:InitialConnections", "16"),
    ("Delivery:Throttle:MaxMessagesPerMinute", "600000"),
    ("Delivery:Throttle:InitialMessagesPerMinute", "600000"),
    ("Delivery:Throttle:MaxMessagesPerConnection", "1000"),
    ("Webhooks:AllowHttp", "true"),
    ("Webhooks:PollInterval", "00:00:00.030"),
    ("Inbound:Action:PollInterval", "00:00:00.030"),
    ("Backup:Enabled", "false"),
];

pub(crate) struct Internet {
    pub(crate) remote: RemoteServer,
    pub(crate) dns: Arc<StaticDns>,
    link: TcpProxy,
}

impl Internet {
    pub(crate) async fn reliable() -> Self {
        Self::losing_answers(|| false).await
    }

    pub(crate) async fn losing_one_answer_in(one_in: usize, seed: u64) -> Self {
        let random = Mutex::new(Random::new(seed));
        Self::losing_answers(move || random.lock().unwrap_or_else(PoisonError::into_inner).chance(one_in)).await
    }

    pub(crate) async fn losing_answers(loses_answer: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        Self::connect(RemoteOptions::default(), loses_answer).await
    }

    pub(crate) async fn offering_start_tls() -> Self {
        Self::connect(RemoteOptions { offers_start_tls: true, ..RemoteOptions::default() }, || false).await
    }

    async fn connect(options: RemoteOptions, loses_answer: impl Fn() -> bool + Send + Sync + 'static) -> Self {
        let remote = RemoteServer::start(MX_HOST, options);
        let link = TcpProxy::losing_answers(("127.0.0.1".to_owned(), remote.mx_port()), loses_answer).await;
        let internet = Self { remote, dns: Arc::new(StaticDns::default()), link };
        for domain in DOMAINS_OF_THE_REMOTE {
            internet.add_domain(domain);
        }

        internet
    }

    pub(crate) fn add_domain(&self, domain: &str) {
        let host = format!("mx.{domain}");
        self.dns.mx(domain, 10, &host).address(&host, "127.0.0.1");
    }

    pub(crate) fn publish_the_certificate(&self) {
        let port = self.link.port();
        let fingerprint = digest(&SHA256, self.remote.certificate());
        let record_name = tlsa_name(MX_HOST, port).expect("a host name");
        self.dns.tlsa(MX_HOST, port, [3, 0, 1], fingerprint.as_ref());
        self.dns.authenticate(&["dest.example", MX_HOST, &record_name]);
    }

    pub(crate) fn disconnect(&self) {
        self.link.turn_connections_away();
    }

    pub(crate) fn reconnect(&self) {
        self.link.take_connections();
    }

    pub(crate) fn lost_answers(&self) -> usize {
        self.link.lost_answers()
    }

    pub(crate) fn notices(&self) -> Vec<ReceivedMessage> {
        let mut messages = self.remote.messages();
        messages.retain(|message| message.sender.is_empty());
        messages
    }

    pub(crate) fn deliveries(&self) -> Vec<ReceivedMessage> {
        let mut messages = self.remote.messages();
        messages.retain(|message| !message.sender.is_empty());
        messages
    }

    pub(crate) fn defer_the_destination(&self) {
        self.remote.answer_messages(|message| goes_to_the_destination(message).then(temporary_refusal));
    }

    pub(crate) fn accept_everything(&self) {
        self.remote.take_messages();
    }
}

pub(crate) fn goes_to_the_destination(message: &ReceivedMessage) -> bool {
    message.recipients.iter().any(|recipient| recipient.ends_with("@dest.example"))
}

pub(crate) fn temporary_refusal() -> Reply {
    Reply::new(451, Some("4.3.0"), "Try again later")
}

pub(crate) fn no_such_user() -> Reply {
    Reply::new(550, Some("5.1.1"), "No such user")
}

pub(crate) fn mailbox_busy() -> Reply {
    Reply::new(451, Some("4.2.1"), "Mailbox busy")
}

pub(crate) fn greylisted() -> Reply {
    Reply::new(451, Some("4.7.1"), "Greylisted")
}

pub(crate) fn subject_of(message: &ReceivedMessage) -> String {
    let text = message.text();
    let subject = text.lines().find_map(|line| line.strip_prefix("Subject: ")).expect("a subject");
    subject.to_owned()
}

pub(crate) struct World {
    pub(crate) store: TestStore,
    pub(crate) internet: Arc<Internet>,
    pub(crate) acme: Tenant,
    settings: Vec<(String, String)>,
    start_mode: StartMode,
    http_roots: RootCertStore,
}

impl Deref for World {
    type Target = TestStore;

    fn deref(&self) -> &TestStore {
        &self.store
    }
}

impl TestStore {
    pub(crate) async fn add_smtp_credential(&self, tenant: &Tenant, user_name: &str, password: &str) {
        let credential = SmtpCredential {
            id: ids::new_id(),
            tenant_id: tenant.id,
            user_name: user_name.to_owned(),
            password_hash: passwords::hash_with(password, 2000.try_into().expect("not zero")),
            enabled: true,
            created_at: START,
        };
        self.config.upsert_smtp_credential(&credential).await.expect("the credential is saved");
    }
}

impl World {
    pub(crate) async fn new(store: TestStore) -> Self {
        Self::around(store, Internet::reliable().await).await
    }

    pub(crate) async fn around(store: TestStore, internet: Internet) -> Self {
        let acme = store.add_tenant("Acme", START, true).await;
        let domain = domain_of(&acme, "example.org", DomainStatus::Verified);
        store.save_domain(Domain { next_check_at: None, ..domain }).await;
        store.add_smtp_credential(&acme, SUBMITTER, SUBMITTER_PASSWORD).await;
        let certificate = &LocalhostTls::shared().certificate;
        let chain_file = store.write_file("server.crt", pem_of(&certificate.encoded));
        let key_file = store.write_file("server.key", key_pem(certificate));
        let mut settings: Vec<_> =
            FAST_SERVER.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())).collect();
        settings.push(("Tls:CertificatePath".to_owned(), chain_file.display().to_string()));
        settings.push(("Tls:KeyPath".to_owned(), key_file.display().to_string()));
        Self {
            store,
            internet: Arc::new(internet),
            acme,
            settings,
            start_mode: StartMode::Normal,
            http_roots: RootCertStore::empty(),
        }
    }

    pub(crate) fn with_settings(mut self, settings: &[(&str, &str)]) -> Self {
        self.settings.extend(settings.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned())));
        self
    }

    pub(crate) fn in_mode(self, start_mode: StartMode) -> Self {
        Self { start_mode, ..self }
    }

    pub(crate) fn with_http_roots(self, http_roots: RootCertStore) -> Self {
        Self { http_roots, ..self }
    }

    pub(crate) async fn twin(&self) -> Self {
        Self {
            store: self.store.twin().await,
            internet: Arc::clone(&self.internet),
            acme: self.acme.clone(),
            settings: self.settings.clone(),
            start_mode: self.start_mode,
            http_roots: self.http_roots.clone(),
        }
    }

    pub(crate) async fn build(&self) -> Runtime {
        let settings: Vec<_> = self.settings.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect();
        let settings = loaded(&settings);
        assert!(settings.is_valid(), "{:?}", settings.problems);
        let http = HttpClient::start(self.http_roots.clone(), HttpClientOptions::default());
        let network = Network {
            dns: self.internet.dns.clone(),
            http: http.expect("an HTTP client"),
            https: ScriptedHttps::answering(|_| Ok(https_response(404, "", ""))),
            trusted_roots: Arc::new(LocalhostTls::shared().trusted_roots()),
            remote_port: PortOfHost::always(self.internet.link.port()),
            microsoft: None,
            assumed_client: None,
        };
        let parts = RuntimeParts {
            settings: Arc::new(settings),
            storage: Arc::clone(&self.storage),
            clock: self.clock.clone(),
            log: self.log.clone(),
            tracer: MessageTracer::disabled(),
            secrets: Arc::new(PlainSecrets),
            network,
            start_mode: self.start_mode,
        };
        Runtime::build(parts).await.unwrap_or_else(|error| panic!("the server is built: {error:?}"))
    }

    pub(crate) async fn start(self) -> ServerRig {
        let runtime = Arc::new(self.build().await);
        let services = RunningServices::start(Arc::clone(&runtime)).await;
        let services = services.unwrap_or_else(|error| panic!("the server starts: {error:?}"));
        ServerRig { world: self, runtime, services }
    }

    async fn reopened(self) -> Self {
        Self { store: self.store.reopen().await, ..self }
    }

    pub(crate) async fn message_events(&self, message_id: Uuid) -> Vec<MessageEvent> {
        self.history.events(self.acme.id, message_id).await.expect("the history is readable")
    }

    pub(crate) async fn attempts_of(&self, message_id: Uuid) -> Vec<MessageEvent> {
        let mut events = self.message_events(message_id).await;
        events.retain(|event| event.event_type == MessageEventType::Deferred || is_final(event.event_type));
        events.sort_by_key(|event| event.at);
        events
    }

    pub(crate) async fn final_states_of(&self, message_id: Uuid) -> BTreeMap<String, MessageEventType> {
        let mut states = BTreeMap::new();
        for event in self.message_events(message_id).await {
            if is_final(event.event_type) {
                let recipient = event.recipient.expect("a final state is about a recipient");
                let earlier = states.insert(recipient.clone(), event.event_type);
                assert_eq!(earlier, None, "{recipient} of {message_id} has two final states");
            }
        }

        states
    }

    pub(crate) async fn final_state_of(&self, message_id: Uuid) -> Option<MessageEventType> {
        let states = self.final_states_of(message_id).await;
        assert!(states.len() <= 1, "{states:?}");
        states.into_values().next()
    }

    pub(crate) async fn is_flagged(&self, message_id: Uuid) -> bool {
        let events = self.message_events(message_id).await;
        events.iter().any(|event| event.event_type == MessageEventType::PossibleDuplicate)
    }

    pub(crate) async fn all_messages(&self) -> Vec<MessageSummary> {
        let mut query = MessageQuery { tenant_id: Some(self.acme.id), limit: 200, ..MessageQuery::default() };
        let mut messages = Vec::new();
        loop {
            let page = self.history.search(&query).await.expect("the history is readable");
            messages.extend(page.items);
            query.cursor = page.next_cursor;
            if query.cursor.is_none() {
                return messages;
            }
        }
    }

    pub(crate) async fn count_of(&self, counter: StatCounter) -> i64 {
        self.statistics.flush().await.expect("the statistics are saved");
        let (from, to) = (START - 2 * DAY, self.now() + 2 * DAY);
        let rows = self.statistics.query(Some(self.acme.id), from, to, StatPeriod::Hour).await;
        rows.expect("the statistics are readable").iter().map(|row| row.counts.get(counter)).sum()
    }

    pub(crate) async fn queue_state(&self) -> QueueStatistics {
        self.queue.statistics().await.expect("the queue is readable")
    }

    pub(crate) async fn call_for(&self, url: &str, event_types: &[&str]) -> WebhookEndpoint {
        let networks = Setting {
            key: webhook_networks::SETTING_KEY.to_owned(),
            tenant_id: Some(self.acme.id),
            value_json: "\"127.0.0.0/8\"".to_owned(),
            updated_at: self.now(),
        };
        self.config.set_setting(&networks).await.expect("the setting is saved");
        let secret = PlainSecrets.protect(WEBHOOK_SECRET.as_bytes(), SecretPurpose::WebhookSecret);
        let endpoint = WebhookEndpoint {
            id: ids::new_id(),
            tenant_id: self.acme.id,
            url: url.to_owned(),
            secret_protected: secret.expect("a protected secret"),
            event_types: event_types.iter().map(|name| (*name).to_owned()).collect(),
            enabled: true,
            disabled_reason: None,
            disabled_at: None,
            created_at: self.now(),
            failing_since: None,
        };
        self.config.upsert_webhook_endpoint(&endpoint).await.expect("the endpoint is saved");
        endpoint
    }
}

fn is_final(event_type: MessageEventType) -> bool {
    use MessageEventType::{Bounced, Cancelled, Delivered, Expired, Suppressed};
    matches!(event_type, Bounced | Cancelled | Delivered | Expired | Suppressed)
}

pub(crate) struct ServerRig {
    pub(crate) world: World,
    pub(crate) runtime: Arc<Runtime>,
    services: RunningServices,
}

impl Deref for ServerRig {
    type Target = World;

    fn deref(&self) -> &World {
        &self.world
    }
}

impl ServerRig {
    pub(crate) async fn start(store: TestStore) -> Self {
        World::new(store).await.start().await
    }

    pub(crate) async fn stop(self) -> World {
        self.services.stop().await;
        self.world.reopened().await
    }

    pub(crate) async fn crash(self) -> World {
        self.world.storage.close().await;
        self.services.stop().await;
        self.world.reopened().await
    }

    pub(crate) async fn restart(self) -> Self {
        self.stop().await.start().await
    }

    pub(crate) async fn shut_down(self) {
        self.services.stop().await;
        self.world.storage.close().await;
    }

    pub(crate) fn listener(&self, name: &str) -> SocketAddr {
        self.services.listeners().address_of(name).unwrap_or_else(|| panic!("no listener {name}"))
    }

    pub(crate) fn imap_address(&self) -> SocketAddr {
        self.services.imap().expect("mail apps are served").address()
    }

    pub(crate) fn open_sessions(&self) -> usize {
        self.services.listeners().open_connections()
    }

    pub(crate) async fn connect(&self, listener: &str) -> RawSmtpClient {
        let mut client = RawSmtpClient::connect(self.listener(listener)).await;
        client.expect(220).await;
        client.ehlo().await;
        client
    }

    pub(crate) async fn greeting(&self, listener: &str) -> u16 {
        let mut client = RawSmtpClient::connect(self.listener(listener)).await;
        client.read_reply().await.expect("a greeting").code()
    }

    pub(crate) async fn sign_in(&self) -> RawSmtpClient {
        let mut client = self.connect("submission").await;
        client.command("STARTTLS", 220).await;
        client.start_tls().await.expect("an encrypted connection");
        client.ehlo().await;
        client.command(&sign_in_command(SUBMITTER_PASSWORD), 235).await;
        client
    }

    pub(crate) async fn submit(&self, subject: &str, recipients: &[&str]) -> Uuid {
        let mut client = self.sign_in().await;
        let reply = send(&mut client, SENDER, recipients, &message_about(subject, recipients)).await;
        let text = reply.to_string();
        assert_eq!(reply.code(), 250, "{text}");
        let id = text.split_whitespace().find_map(|word| Uuid::try_parse(word.trim_matches('.')).ok());
        id.unwrap_or_else(|| panic!("no message id in {text}"))
    }

    pub(crate) async fn accept(&self, subject: &str, recipients: &[&str]) -> Uuid {
        let message = message_about(subject, recipients);
        let submission = Submission {
            message_id: None,
            envelope_from: address(SENDER),
            ..submission(&self.acme, message, recipients)
        };
        let message_id = accepted(self.runtime.intake.submitter.submit(submission).await);
        self.runtime.outbound.delivery.wake();
        message_id
    }

    pub(crate) async fn is_idle(&self) -> bool {
        let QueueStatistics { leased, oldest_due_at, .. } = self.queue_state().await;
        let is_nothing_due = oldest_due_at.is_none_or(|due_at| due_at > self.now());
        self.runtime.outbound.delivery.pending_groups() == 0 && leased == 0 && is_nothing_due
    }

    pub(crate) async fn settle(&self) {
        let mut quiet_looks = 0;
        let is_settled = async || {
            quiet_looks = if self.is_idle().await { quiet_looks + 1 } else { 0 };
            quiet_looks >= QUIET_LOOKS
        };
        eventually("the server has nothing to do", is_settled).await;
    }

    pub(crate) async fn move_to(&self, at: OffsetDateTime) {
        let is_another_day = at.date() != self.now().date();
        if is_another_day {
            self.storage.maintenance.run(at).await.expect("the maintenance runs");
        }

        if let Ok(ahead) = Duration::try_from(at - self.now()) {
            self.pass(ahead);
        }

        self.runtime.outbound.delivery.wake();
    }

    pub(crate) async fn step(&self) -> bool {
        self.settle().await;
        let Some(due_at) = self.queue_state().await.oldest_due_at else {
            return false;
        };
        self.move_to(due_at).await;
        true
    }

    pub(crate) async fn run_until(&self, end: OffsetDateTime) {
        self.settle().await;
        while self.queue_state().await.oldest_due_at.is_some_and(|due_at| due_at <= end) {
            self.step().await;
            self.settle().await;
        }

        self.move_to(end).await;
        self.settle().await;
    }

    pub(crate) async fn run_for(&self, time: Duration) {
        self.run_until(self.now() + time).await;
    }

    pub(crate) async fn run_until_quiet(&self) {
        while self.step().await {}
    }

    pub(crate) async fn until_final(&self, message_id: Uuid) -> BTreeMap<String, MessageEventType> {
        eventually("a final state", async || !self.final_states_of(message_id).await.is_empty()).await;
        self.final_states_of(message_id).await
    }
}

pub(crate) fn sign_in_command(password: &str) -> String {
    let credentials = PlainCredentials {
        authorization_id: String::new(),
        user_name: SUBMITTER.to_owned(),
        password: password.to_owned(),
    };
    format!("AUTH PLAIN {}", credentials.initial_response())
}

pub(crate) fn message_about(subject: &str, recipients: &[&str]) -> String {
    let id = ids::compact(ids::new_id());
    format!(
        "From: Acme <{SENDER}>\r\nTo: {}\r\nSubject: {subject}\r\nMessage-ID: <{id}@example.org>\r\n\
         Date: Mon, 12 Oct 2026 12:30:00 +0000\r\n\r\nbody of {subject}\r\n",
        recipients.join(", ")
    )
}
