use std::ops::{Deref, Index};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use bytes::Bytes;
use eggmail_core::secrets::SecretProtector;
use eggmail_core::{BoxFuture, ids};
use eggmail_http_client::{HttpClient, HttpClientOptions, Reach};
use eggmail_observability::MetricCatalog;
use eggmail_observability::health::HealthCheck;
use eggmail_policy::{VerificationOptions, VerificationSchedule};
use eggmail_server::api::agents::oauth::clients::ClientDocuments;
use eggmail_server::api::authentication::Scope;
use eggmail_server::api::call::ClientConnection;
use eggmail_server::api::errors::ErrorCode;
use eggmail_server::api::unsubscribe::UnsubscribeLinks;
use eggmail_server::api::{Api, ApiServices};
use eggmail_server::audit::AuditLog;
use eggmail_server::change_signal::ChangeSignal;
use eggmail_server::company_upkeep::Holds;
use eggmail_server::domains::checker::DomainChecker;
use eggmail_server::domains::records::RecordOptions;
use eggmail_server::domains::registration::DomainRegistrar;
use eggmail_server::domains::verification::DomainVerification;
use eggmail_server::health::{CertificateCheck, HealthMonitor, StorageCheck};
use eggmail_server::imports::connector::Connector;
use eggmail_server::imports::microsoft::MicrosoftEndpoints;
use eggmail_server::imports::{ImportNetwork, ImportServices, Imports};
use eggmail_server::ingest::Wake;
use eggmail_server::mailboxes::mail_writer::MailWriter;
use eggmail_server::mailboxes::quotas::MailboxQuotas;
use eggmail_server::mailboxes::sending::{MailboxSender, MailboxSenderServices};
use eggmail_server::mailboxes::spam_lessons::SpamLessons;
use eggmail_server::mailboxes::watch::MailWatch;
use eggmail_server::maintenance::Maintenance;
use eggmail_server::oidc::OidcClient;
use eggmail_server::oidc::companies::{CompanyProviderServices, CompanyProviders};
use eggmail_server::personal_collections::PersonalCollections;
use eggmail_server::platform_events::PlatformEvents;
use eggmail_server::protection::virus_scan::VirusScanner;
use eggmail_server::secrets::bounce_keys::BounceKeyRotation;
use eggmail_server::security::api_keys::{self, KeyKind};
use eggmail_server::security::auth_throttle::{AuthThrottle, AuthThrottleOptions, SharedFailures};
use eggmail_server::spam_filter::SpamFilter;
use eggmail_server::storage_switch::{
    Preflight, StorageSwitch, SwitchError, SwitchRequest, SwitchResult, SwitchStatus,
};
use eggmail_server::stored_bodies::StoredBodies;
use eggmail_server::submission::SubmissionOptions;
use eggmail_server::tls::certificate_orders::CertificateOrders;
use eggmail_server::tls::served_certificates::{CertificateOptions, ServedCertificates};
use eggmail_server::web_push::WebPush;
use eggmail_server::webhook_networks::WebhookNetworks;
use eggmail_smtp_server::MailGate;
use eggmail_storage::records::{
    AdminApiKey, ApiKey, DashboardRole, DashboardSession, DashboardUser, Domain, DomainStatus, Tenant,
};
use eggmail_testkit::{LocalhostTls, PlainSecrets, StaticDns};
use http::{HeaderMap, HeaderName, HeaderValue, Method, Request, Response, StatusCode, header};
use http_body_util::BodyExt as _;
use rustls::RootCertStore;
use serde_json::Value;
use tower::ServiceExt as _;
use uuid::Uuid;

use crate::delivery_rig::DeliveryParts;
use crate::gateway_rig::gateway_on;
use crate::intake_rig::{BOUNCE_DOMAIN, key_ring, submission_options, submitter_with};
use crate::settings_rig::loaded;
use crate::stores::{START, TestStore, only};

pub(crate) const SPF_INCLUDE: &str = "spf.egg.test";
pub(crate) const MAX_FAILED_SIGN_INS: usize = 5;
pub(crate) const LOCKOUT: Duration = Duration::from_secs(10 * 60);
const BETWEEN_MAIL_CHECKS: Duration = Duration::from_millis(100);
const SESSION_LIFETIME: Duration = Duration::from_hours(60 * 24);

pub(crate) struct ApiSetup {
    pub(crate) settings: Vec<(&'static str, &'static str)>,
    pub(crate) health_checks: Vec<Arc<dyn HealthCheck>>,
    pub(crate) storage_switch: Arc<dyn StorageSwitch>,
    pub(crate) metrics: Option<Arc<MetricCatalog>>,
    pub(crate) certificate_orders: Option<CertificateOrders>,
    pub(crate) shared_throttle_key: Option<&'static [u8]>,
    pub(crate) secrets: Arc<dyn SecretProtector>,
    pub(crate) mail_gate: MailGate,
    pub(crate) microsoft: Option<MicrosoftEndpoints>,
    pub(crate) scanner: Option<Arc<VirusScanner>>,
}

impl Default for ApiSetup {
    fn default() -> Self {
        Self {
            settings: Vec::new(),
            health_checks: Vec::new(),
            storage_switch: Arc::new(NoSwitch),
            metrics: None,
            certificate_orders: None,
            shared_throttle_key: None,
            secrets: Arc::new(PlainSecrets),
            mail_gate: MailGate::default(),
            microsoft: None,
            scanner: None,
        }
    }
}

pub(crate) fn with_settings(settings: &[(&'static str, &'static str)]) -> ApiSetup {
    ApiSetup { settings: settings.to_vec(), ..ApiSetup::default() }
}

pub(crate) struct NoSwitch;

impl NoSwitch {
    fn refuse<T: Send + 'static>() -> BoxFuture<'static, SwitchResult<T>> {
        Box::pin(async { Err(SwitchError::NotReady("Switching the storage is not available.".to_owned())) })
    }
}

impl StorageSwitch for NoSwitch {
    fn preflight(&self, _request: SwitchRequest) -> BoxFuture<'_, SwitchResult<Preflight>> {
        Self::refuse()
    }

    fn start(&self, _request: SwitchRequest, _export_passphrase: String) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Self::refuse()
    }

    fn status(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Box::pin(async { Ok(SwitchStatus { available: false, ..SwitchStatus::in_state("none") }) })
    }

    fn confirm(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Self::refuse()
    }

    fn activate(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Self::refuse()
    }

    fn roll_back(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Self::refuse()
    }

    fn finalize(&self) -> BoxFuture<'_, SwitchResult<SwitchStatus>> {
        Self::refuse()
    }
}

#[derive(Clone, Default)]
pub(crate) struct WakeCounter(Arc<AtomicUsize>);

impl WakeCounter {
    fn wake(&self) -> Wake {
        let count = Arc::clone(&self.0);
        Arc::new(move || {
            count.fetch_add(1, Ordering::SeqCst);
        })
    }

    pub(crate) fn count(&self) -> usize {
        self.0.load(Ordering::SeqCst)
    }
}

pub(crate) struct ApiServer {
    pub(crate) api: Arc<Api>,
    pub(crate) dns: Arc<StaticDns>,
    pub(crate) mail_watch: Arc<MailWatch>,
    pub(crate) push: Arc<WebPush>,
    pub(crate) certificates: Arc<ServedCertificates>,
    pub(crate) delivery_wakes: WakeCounter,
    pub(crate) inbound_action_wakes: WakeCounter,
    pub(crate) route_refreshes: WakeCounter,
}

impl ApiServer {
    pub(crate) fn start(store: &TestStore, setup: ApiSetup) -> Self {
        let defaults =
            [("Hostname", "localhost"), ("Delivery:BounceDomain", BOUNCE_DOMAIN), ("Api:SpfInclude", SPF_INCLUDE)];
        let settings = loaded(&[&defaults[..], &setup.settings[..]].concat());
        assert!(settings.is_valid(), "{:?}", settings.problems);
        let settings = Arc::new(settings);
        let values = &settings.settings;
        let (config, clock) = (store.config.clone(), Arc::clone(&store.clock));
        let secrets = setup.secrets;
        let dns = Arc::new(StaticDns::default());
        let (submitter, changes) = submitter_with(
            store,
            SubmissionOptions {
                max_message_bytes: usize::try_from(values.smtp.max_message_size).expect("a message fits in memory"),
                cache_lifetime: Duration::ZERO,
                ..submission_options()
            },
        );
        let registrar = DomainRegistrar {
            config: config.clone(),
            secrets: secrets.clone(),
            clock: clock.clone(),
            options: Arc::new(RecordOptions::of_settings(values)),
            schedule: VerificationSchedule::new(VerificationOptions::default()).expect("the default schedule is valid"),
            changes: changes.domains,
        };
        let checker = DomainChecker::new(dns.clone(), clock.clone());
        let platform_events = PlatformEvents::new(&store.storage, clock.clone(), store.log.clone(), true);
        let throttle = AuthThrottleOptions {
            max_failures: MAX_FAILED_SIGN_INS,
            window: LOCKOUT,
            ..AuthThrottleOptions::default()
        };
        let shared_failures = setup
            .shared_throttle_key
            .map(|key| SharedFailures::new(store.coordination.clone().expect("replicas share this store"), key));
        let throttle = AuthThrottle::new(clock.clone(), store.log.clone(), throttle, shared_failures);
        let own_checks: [Arc<dyn HealthCheck>; 2] = [
            Arc::new(StorageCheck(Arc::clone(&store.storage))),
            Arc::new(CertificateCheck { config: config.clone(), clock: clock.clone(), acme: values.acme.clone() }),
        ];
        let health_checks = own_checks.into_iter().chain(setup.health_checks).collect();
        let bounce_keys = BounceKeyRotation::new(
            config.clone(),
            secrets.clone(),
            key_ring(),
            clock.clone(),
            store.log.clone(),
            values.secrets.bounce_key_rotation_days,
            values.inbound.srs_max_age_days,
        );
        let no_orders = || CertificateOrders::new(None, store.log.clone());
        let (delivery_wakes, inbound_action_wakes, route_refreshes) =
            (WakeCounter::default(), WakeCounter::default(), WakeCounter::default());
        let http = HttpClient::start(RootCertStore::empty(), HttpClientOptions::default()).expect("TLS can be set up");
        let trusted_roots = LocalhostTls::shared().trusted_roots();
        let documents = HttpClient::start(trusted_roots, HttpClientOptions::default()).expect("TLS can be set up");
        let oidc =
            OidcClient::of_settings(values, http.clone(), clock.clone()).expect("the sign-in settings are usable");
        let submitter = Arc::new(submitter);
        let mail_writer = MailWriter::new(store.mail.clone(), None);
        let mail_watch = Arc::new(MailWatch::new(store.mail.clone(), store.log.clone()));
        let quotas = MailboxQuotas::new(
            Arc::clone(&store.storage),
            platform_events.clone(),
            store.log.clone(),
            values.mail.default_quota_bytes,
        );
        let company_changes = Arc::<ChangeSignal>::default();
        let protection = store.protection(setup.scanner, &company_changes);
        let push = store.web_push();
        let deliveries = store.mailbox_delivery(DeliveryParts {
            protection: Arc::clone(&protection),
            push: Arc::clone(&push),
            platform: platform_events.clone(),
            quotas: quotas.clone(),
            wake_delivery: delivery_wakes.wake(),
            wake_actions: inbound_action_wakes.wake(),
        });
        let mailbox_sender = MailboxSender::new(MailboxSenderServices {
            storage: Arc::clone(&store.storage),
            writer: mail_writer.clone(),
            submitter: Arc::clone(&submitter),
            protection,
            quotas: quotas.clone(),
            clock: clock.clone(),
            log: store.log.clone(),
            daily_send_limit: values.mail.daily_send_limit,
            wake_delivery: delivery_wakes.wake(),
        });
        let spam_filter =
            SpamFilter::of_settings(&values.spam_filter, "localhost", http.clone(), clock.clone(), store.log.clone());
        let spam_filter = spam_filter.expect("the spam filter settings are usable");
        let import_network = ImportNetwork {
            http: http.clone(),
            trusted_roots: Arc::new(LocalhostTls::shared().trusted_roots()),
            microsoft: setup.microsoft,
        };
        let imports = Imports::new(ImportServices {
            storage: Arc::clone(&store.storage),
            writer: mail_writer.clone(),
            connector: Connector::of_settings(values, import_network).expect("the import settings are usable"),
            secrets: secrets.clone(),
            mail_gate: setup.mail_gate.clone(),
            clock: clock.clone(),
            log: store.log.clone(),
            max_message_bytes: values.smtp.max_message_size,
            quotas: quotas.clone(),
            max_concurrent: values.import.max_concurrent,
        });
        let gateway =
            gateway_on(store, &values.gateway, Arc::clone(&secrets), setup.mail_gate.clone(), delivery_wakes.wake());
        let certificates = Arc::new(ServedCertificates::new(
            config.clone(),
            secrets.clone(),
            clock.clone(),
            store.log.clone(),
            CertificateOptions {
                host_name: values.host_name.clone(),
                follows_host_name: false,
                files: None,
                poll_interval: values.tls.poll_interval,
            },
        ));
        let webhook_networks = Arc::new(WebhookNetworks::new(config.clone(), clock.clone()));
        let company_providers = CompanyProviders::new(CompanyProviderServices {
            config: config.clone(),
            secrets: secrets.clone(),
            http: documents.clone(),
            networks: Arc::clone(&webhook_networks),
            clock: clock.clone(),
            origin: values.dashboard.public_origin(),
        });
        let api = Api::new(ApiServices {
            storage: Arc::clone(&store.storage),
            log: store.log.clone(),
            audit: AuditLog::new(config.clone(), clock.clone(), store.log.clone()),
            holds: Holds::new(Arc::clone(&store.storage)),
            deliveries,
            push: Arc::clone(&push),
            collections: PersonalCollections::new(Arc::clone(&store.storage), clock.clone()),
            unsubscribe_links: UnsubscribeLinks::new(&[7; 32], values.dashboard.public_origin()),
            company_providers,
            company_changes,
            http,
            throttle: Arc::new(throttle),
            submitter,
            mailbox_sender: Arc::new(mailbox_sender),
            mail_writer,
            mail_watch: Arc::clone(&mail_watch),
            quotas,
            time_between_mail_checks: BETWEEN_MAIL_CHECKS,
            spam_lessons: SpamLessons::new(spam_filter.map(Arc::new), store.mail.clone(), StoredBodies::default()),
            imports: Arc::new(imports),
            gateway,
            bodies: StoredBodies::default(),
            certificates: Arc::clone(&certificates),
            verification: Arc::new(DomainVerification::new(
                registrar,
                checker,
                platform_events.clone(),
                store.log.clone(),
            )),
            platform_events,
            client_documents: ClientDocuments::new(documents, Reach::Anywhere),
            dns: dns.clone(),
            health: Arc::new(HealthMonitor::new(health_checks, clock.clone(), store.log.clone())),
            metrics: setup.metrics,
            maintenance: Arc::new(Maintenance::new(Arc::clone(&store.storage), clock.clone(), store.log.clone())),
            bounce_keys: Arc::new(bounce_keys),
            certificate_orders: Arc::new(setup.certificate_orders.unwrap_or_else(no_orders)),
            storage_switch: setup.storage_switch,
            mail_gate: setup.mail_gate,
            webhook_networks,
            oidc: oidc.map(Arc::new),
            inbound_changes: Arc::new(ChangeSignal::default()),
            content_setting_changes: changes.content_settings,
            wake_delivery: delivery_wakes.wake(),
            wake_inbound_actions: inbound_action_wakes.wake(),
            refresh_routes: route_refreshes.wake(),
            settings,
            secrets,
            clock,
        });
        Self { api, dns, mail_watch, push, certificates, delivery_wakes, inbound_action_wakes, route_refreshes }
    }

    pub(crate) fn router(&self) -> Router {
        Arc::clone(&self.api).router()
    }

    pub(crate) fn anonymous(&self) -> Client {
        Client::of(self.router())
    }
}

pub(crate) struct ApiRig {
    pub(crate) store: TestStore,
    pub(crate) server: ApiServer,
    pub(crate) acme: Tenant,
    pub(crate) globex: Tenant,
}

impl Deref for ApiRig {
    type Target = TestStore;

    fn deref(&self) -> &TestStore {
        &self.store
    }
}

impl ApiRig {
    pub(crate) async fn new(store: TestStore) -> Self {
        Self::with(store, ApiSetup::default()).await
    }

    pub(crate) async fn with(store: TestStore, setup: ApiSetup) -> Self {
        let server = ApiServer::start(&store, setup);
        let acme = add_tenant(&store, "Acme Corp", "acme").await;
        let globex = add_tenant(&store, "Globex", "globex").await;
        store.add_domain(&acme, "example.com", DomainStatus::Verified).await;
        store.add_domain(&globex, "globex.test", DomainStatus::Verified).await;
        let rig = Self { store, server, acme, globex };
        rig.add_user("root", DashboardRole::Admin, None).await;
        rig.add_user("alice", DashboardRole::Tenant, Some(&rig.acme)).await;
        rig.add_user("bob", DashboardRole::Tenant, Some(&rig.globex)).await;
        rig
    }

    pub(crate) fn anonymous(&self) -> Client {
        self.server.anonymous()
    }

    pub(crate) async fn signed_in(&self, name: &str) -> Client {
        self.store.signed_in_to(self.server.router(), name).await
    }

    pub(crate) async fn admin_of(&self, tenant: &Tenant) -> Client {
        self.signed_in("root").await.acting_for(tenant.id)
    }

    pub(crate) async fn key_of(&self, tenant: &Tenant) -> Client {
        self.key_with(tenant, &Scope::ALL).await
    }

    pub(crate) async fn key_with(&self, tenant: &Tenant, scopes: &[Scope]) -> Client {
        self.anonymous().with_key(&self.add_key(tenant, scopes).await)
    }

    pub(crate) async fn admin_key_with(&self, scopes: &[&str]) -> Client {
        self.anonymous().with_key(&self.add_admin_key(scopes).await)
    }

    pub(crate) async fn acme_key(&self) -> Client {
        self.key_of(&self.acme).await
    }

    pub(crate) async fn domain_of(&self, tenant: &Tenant) -> Domain {
        only(self.config.domains(Some(tenant.id)).await.expect("the domains are readable"))
    }

    pub(crate) async fn suspend(&self, tenant: &Tenant) {
        let suspended = Tenant { enabled: false, ..tenant.clone() };
        self.config.upsert_tenant(&suspended).await.expect("the tenant is saved");
    }
}

impl TestStore {
    pub(crate) async fn user(&self, name: &str) -> DashboardUser {
        let user = self.config.find_dashboard_user(name).await.expect("the users are readable");
        user.unwrap_or_else(|| panic!("no user {name}"))
    }

    pub(crate) async fn signed_in_to(&self, router: Router, name: &str) -> Client {
        let user = self.user(name).await;
        let secret = api_keys::generate(KeyKind::Tenant).token;
        let csrf_token = ids::compact(ids::new_id());
        let session = DashboardSession {
            id_hash: api_keys::digest_of(&secret),
            user_id: user.id,
            csrf_token: csrf_token.clone(),
            created_at: self.now(),
            last_seen_at: self.now(),
            expires_at: self.now() + SESSION_LIFETIME,
            is_remembered: false,
            address: None,
            program: None,
            signed_in_by: "password".to_owned(),
        };
        self.config.add_dashboard_session(&session).await.expect("the session is saved");
        Client::of(router).with_session(&secret, &csrf_token)
    }

    pub(crate) async fn add_key(&self, tenant: &Tenant, scopes: &[Scope]) -> String {
        let generated = api_keys::generate(KeyKind::Tenant);
        let key = ApiKey {
            id: ids::new_id(),
            tenant_id: tenant.id,
            name: "test key".to_owned(),
            prefix: generated.display_prefix,
            key_hash: generated.digest,
            scopes: Scope::to_stored(scopes),
            created_at: self.now(),
            last_used_at: None,
            revoked_at: None,
        };
        self.config.add_api_key(&key).await.expect("the key is saved");
        generated.token
    }

    pub(crate) async fn add_admin_key(&self, scopes: &[&str]) -> String {
        let generated = api_keys::generate(KeyKind::Admin);
        let key = AdminApiKey {
            id: ids::new_id(),
            name: "platform".to_owned(),
            prefix: generated.display_prefix,
            key_hash: generated.digest,
            scopes: scopes.join(","),
            created_at: self.now(),
            last_used_at: None,
            revoked_at: None,
        };
        self.config.add_admin_api_key(&key).await.expect("the key is saved");
        generated.token
    }
}

async fn add_tenant(store: &TestStore, name: &str, slug: &str) -> Tenant {
    let tenant = Tenant {
        id: ids::new_id(),
        name: name.to_owned(),
        slug: slug.to_owned(),
        enabled: true,
        created_at: START,
        store_attachments: false,
        external_id: None,
        quota_bytes: None,
        policy_json: None,
        sending_address_id: None,
    };
    store.config.upsert_tenant(&tenant).await.expect("the tenant is saved");
    tenant
}

#[derive(Clone)]
pub(crate) struct Client {
    router: Router,
    address: &'static str,
    is_encrypted: bool,
    is_on_admin_key_port: bool,
    headers: HeaderMap,
    csrf_token: Option<String>,
}

impl Client {
    pub(crate) fn of(router: Router) -> Self {
        Self {
            router,
            address: "127.0.0.1",
            is_encrypted: false,
            is_on_admin_key_port: false,
            headers: HeaderMap::new(),
            csrf_token: None,
        }
    }

    pub(crate) fn through(mut self, site: &Router) -> Self {
        self.router = site.clone();
        self
    }

    pub(crate) fn at_address(mut self, address: &'static str) -> Self {
        self.address = address;
        self
    }

    pub(crate) fn over_https(mut self) -> Self {
        self.is_encrypted = true;
        self
    }

    pub(crate) fn on_admin_key_port(mut self) -> Self {
        self.is_on_admin_key_port = true;
        self
    }

    pub(crate) fn with(mut self, name: &str, value: &str) -> Self {
        let name: HeaderName = name.parse().expect("a header name");
        self.headers.insert(name, HeaderValue::from_str(value).expect("a header value"));
        self
    }

    pub(crate) fn with_key(self, token: &str) -> Self {
        self.with("Authorization", &format!("Bearer {token}"))
    }

    pub(crate) fn with_session(self, secret: &str, csrf_token: &str) -> Self {
        let mut client = self.with("Cookie", &format!("eggmail_session={secret}"));
        client.csrf_token = Some(csrf_token.to_owned());
        client
    }

    pub(crate) fn acting_for(self, tenant_id: Uuid) -> Self {
        self.with("X-Tenant-Id", &ids::compact(tenant_id))
    }

    pub(crate) fn without_csrf_token(mut self) -> Self {
        self.csrf_token = None;
        self
    }

    pub(crate) fn csrf_token(&self) -> &str {
        self.csrf_token.as_deref().expect("a session has a token")
    }

    pub(crate) fn cookie(&self) -> &str {
        self.headers[header::COOKIE].to_str().expect("a cookie is text")
    }

    pub(crate) async fn sign_in(&self, name: &str, password: &str) -> Answer {
        self.post("/api/v1/session", serde_json::json!({ "user": name, "password": password })).await
    }

    pub(crate) async fn get(&self, path: &str) -> Answer {
        self.send(Method::GET, path, None, Bytes::new()).await
    }

    pub(crate) async fn delete(&self, path: &str) -> Answer {
        self.send(Method::DELETE, path, None, Bytes::new()).await
    }

    pub(crate) async fn post_nothing(&self, path: &str) -> Answer {
        self.send(Method::POST, path, None, Bytes::new()).await
    }

    pub(crate) async fn post(&self, path: &str, body: Value) -> Answer {
        self.send_json(Method::POST, path, &body.to_string()).await
    }

    pub(crate) async fn put(&self, path: &str, body: Value) -> Answer {
        self.send_json(Method::PUT, path, &body.to_string()).await
    }

    pub(crate) async fn patch(&self, path: &str, body: Value) -> Answer {
        self.send_json(Method::PATCH, path, &body.to_string()).await
    }

    pub(crate) async fn send_message(&self, members: Value) -> Answer {
        self.post("/api/v1/messages", message_with(members)).await
    }

    pub(crate) async fn sent(&self, members: Value) -> String {
        self.send_message(members).await.is_accepted().id()
    }

    pub(crate) async fn send_json(&self, method: Method, path: &str, body: &str) -> Answer {
        self.send(method, path, Some("application/json"), Bytes::copy_from_slice(body.as_bytes())).await
    }

    pub(crate) async fn send(&self, method: Method, path: &str, content_type: Option<&str>, body: Bytes) -> Answer {
        let (parts, body) = self.response(method, path, content_type, body).await.into_parts();
        let body = body.collect().await.expect("the answer is readable").to_bytes();
        let json = serde_json::from_slice(&body).unwrap_or_default();
        Answer { status: parts.status, headers: parts.headers, body, json }
    }

    pub(crate) async fn response(
        &self,
        method: Method,
        path: &str,
        content_type: Option<&str>,
        body: Bytes,
    ) -> Response<Body> {
        let needs_token = !matches!(method, Method::GET | Method::HEAD | Method::OPTIONS);
        let mut request = Request::builder().method(method).uri(path);
        if let Some(token) = self.csrf_token.as_deref().filter(|_| needs_token) {
            request = request.header("X-CSRF-Token", token);
        }

        if let Some(content_type) = content_type {
            request = request.header(header::CONTENT_TYPE, content_type);
        }

        if content_type.is_some() || !body.is_empty() {
            request = request.header(header::CONTENT_LENGTH, body.len());
        }

        let mut request = request.body(Body::from(body)).unwrap_or_else(|error| panic!("{path}: {error}"));
        for (name, value) in &self.headers {
            request.headers_mut().insert(name, value.clone());
        }

        let address = self.address.parse().expect("an address");
        request.extensions_mut().insert(ClientConnection {
            address,
            is_encrypted: self.is_encrypted,
            is_on_admin_key_port: self.is_on_admin_key_port,
        });
        self.router.clone().oneshot(request).await.expect("a router always answers")
    }
}

#[derive(Debug)]
pub(crate) struct Answer {
    pub(crate) status: StatusCode,
    pub(crate) headers: HeaderMap,
    pub(crate) body: Bytes,
    pub(crate) json: Value,
}

impl Index<&str> for Answer {
    type Output = Value;

    fn index(&self, name: &str) -> &Value {
        &self.json[name]
    }
}

#[expect(clippy::wrong_self_convention, reason = "the answer is checked and handed on")]
impl Answer {
    pub(crate) fn text(&self) -> &str {
        std::str::from_utf8(&self.body).expect("the answer is text")
    }

    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers.get(name).map(|value| value.to_str().expect("a header is text"))
    }

    pub(crate) fn string(&self, name: &str) -> &str {
        text_of(&self.json[name])
    }

    pub(crate) fn id(&self) -> String {
        self.string("id").to_owned()
    }

    pub(crate) fn uuid(&self) -> Uuid {
        self.string("id").parse().expect("an id")
    }

    pub(crate) fn items(&self) -> &[Value] {
        items_of(&self["items"])
    }

    #[track_caller]
    pub(crate) fn has_status(self, status: StatusCode) -> Self {
        assert_eq!(self.status, status, "{}", String::from_utf8_lossy(&self.body));
        self
    }

    #[track_caller]
    pub(crate) fn is_ok(self) -> Self {
        self.has_status(StatusCode::OK)
    }

    #[track_caller]
    pub(crate) fn is_created(self) -> Self {
        self.has_status(StatusCode::CREATED)
    }

    #[track_caller]
    pub(crate) fn is_accepted(self) -> Self {
        self.has_status(StatusCode::ACCEPTED)
    }

    #[track_caller]
    pub(crate) fn has_no_content(self) -> Self {
        let answer = self.has_status(StatusCode::NO_CONTENT);
        assert!(answer.body.is_empty(), "{answer:?}");
        answer
    }

    #[track_caller]
    pub(crate) fn is_problem(self, code: ErrorCode) -> Self {
        let answer = self.has_status(code.status());
        assert_eq!(answer.header("Content-Type"), Some("application/problem+json"));
        assert_eq!(answer["code"], code.name(), "{answer:?}");
        assert_eq!(answer["status"], code.status().as_u16());
        assert_eq!(answer["title"], code.title());
        assert!(answer.string("request_id").starts_with("req_"), "{answer:?}");
        assert!(!answer.string("detail").is_empty(), "{answer:?}");
        assert!(answer.string("type").ends_with(code.name()), "{answer:?}");
        answer
    }

    #[track_caller]
    pub(crate) fn is_invalid(self, fields: &[&str]) -> Self {
        let answer = self.is_problem(ErrorCode::ValidationFailed);
        assert_eq!(answer.fields(), fields, "{answer:?}");
        answer
    }

    pub(crate) fn fields(&self) -> Vec<&str> {
        self["errors"].as_array().map_or_else(Vec::new, |errors| texts_of(errors, "field"))
    }
}

#[track_caller]
pub(crate) fn text_of(value: &Value) -> &str {
    value.as_str().unwrap_or_else(|| panic!("{value} is not text"))
}

#[track_caller]
pub(crate) fn items_of(value: &Value) -> &[Value] {
    value.as_array().unwrap_or_else(|| panic!("{value} is not a list"))
}

#[track_caller]
pub(crate) fn texts_of<'a>(items: &'a [Value], member: &str) -> Vec<&'a str> {
    items.iter().map(|item| text_of(&item[member])).collect()
}

#[track_caller]
pub(crate) fn one_with<'a>(items: &'a Value, member: &str, value: &str) -> &'a Value {
    let mut found = items_of(items).iter().filter(|item| item[member] == value);
    match (found.next(), found.next()) {
        (Some(only), None) => only,
        _ => panic!("one item with {member} {value} is expected: {items}"),
    }
}

pub(crate) fn message_with(members: Value) -> Value {
    let mut message = serde_json::json!({
        "from": "Acme <noreply@example.com>",
        "to": ["alex@gmail.test"],
        "subject": "Hello",
        "text": "plain body",
    });
    let Value::Object(members) = members else {
        panic!("{members} is not an object");
    };
    message.as_object_mut().expect("a message is an object").extend(members);
    message
}
