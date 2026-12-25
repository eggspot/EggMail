pub mod admin;
pub mod agents;
pub mod answers;
pub mod audited;
pub mod authentication;
pub mod background;
pub mod call;
pub mod compliance;
pub mod composer;
pub mod credentials;
pub mod dmarc;
pub mod domains;
pub mod downloads;
pub mod embedding;
pub mod errors;
pub mod external_ids;
pub mod external_sign_in;
pub mod gateway;
pub mod groups;
pub mod hourly_limit;
pub mod identity_provider;
pub mod inbound;
pub mod json;
pub mod mail;
pub mod mailboxes;
pub mod messages;
pub mod operations;
pub mod own_account;
pub mod people;
pub mod policy;
pub mod protection;
pub mod query;
pub mod routing;
pub mod scim;
pub mod second_step;
pub mod send_budget;
pub mod sending;
pub mod sessions;
pub mod settings;
pub mod statistics;
pub mod suppressions;
pub mod text;
pub mod unsubscribe;
pub mod usage;
pub mod users;
pub mod webhooks;
pub mod whole_changes;

use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::rand;
use axum::Router;
use axum::extract::{MatchedPath, OriginalUri, Request, State};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::Response;
use axum::routing::{get, post};
use eggmail_core::clock::Clock;
use eggmail_core::hex;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::secrets::SecretProtector;
use eggmail_dns::DnsResolver;
use eggmail_http_client::HttpClient;
use eggmail_observability::MetricCatalog;
use eggmail_smtp_server::MailGate;
use eggmail_storage::Storage;
use http::{HeaderName, HeaderValue, Method, header};
use time::OffsetDateTime;

use crate::audit::AuditLog;
use crate::change_signal::ChangeSignal;
use crate::company_upkeep::Holds;
use crate::domains::verification::DomainVerification;
use crate::gateway::Gateway;
use crate::health::HealthMonitor;
use crate::imports::Imports;
use crate::ingest::Wake;
use crate::mailboxes::delivery::MailboxDelivery;
use crate::mailboxes::mail_writer::MailWriter;
use crate::mailboxes::quotas::MailboxQuotas;
use crate::mailboxes::sending::MailboxSender;
use crate::mailboxes::spam_lessons::SpamLessons;
use crate::mailboxes::watch::MailWatch;
use crate::maintenance::Maintenance;
use crate::oidc::OidcClient;
use crate::oidc::companies::CompanyProviders;
use crate::personal_collections::PersonalCollections;
use crate::platform_events::PlatformEvents;
use crate::secrets::bounce_keys::BounceKeyRotation;
use crate::security::auth_throttle::AuthThrottle;
use crate::settings::api::ApiSettings;
use crate::settings::{LoadedSettings, Settings};
use crate::storage_switch::StorageSwitch;
use crate::stored_bodies::StoredBodies;
use crate::submission::Submitter;
use crate::tls::certificate_orders::CertificateOrders;
use crate::tls::served_certificates::ServedCertificates;
use crate::web_push::WebPush;
use crate::webhook_networks::WebhookNetworks;
use agents::oauth::clients::ClientDocuments;
use audited::CallNotes;
use authentication::Authenticator;
use errors::{ApiError, ErrorCode};
use hourly_limit::HourlyLimit;
use mail::events::MailStreams;
use send_budget::SendBudget;
use sessions::Sessions;
use unsubscribe::UnsubscribeLinks;

pub const BASE_PATH: &str = "/api/v1";
const REQUEST_ID: HeaderName = HeaderName::from_static("x-request-id");
const REQUEST_ID_BYTES: usize = 8;
const LOG_SOURCE: &str = "api";
const NEW_CLIENTS_IN_AN_HOUR: usize = 100;
const TOO_MANY_CLIENTS: &str = "Too many new applications from this address. Try again later.";
const LINK_REQUESTS_IN_AN_HOUR: usize = 30;
const TOO_MANY_LINK_REQUESTS: &str = "Too many servers asked for a link from this address. Try again later.";

pub struct ApiServices {
    pub settings: Arc<LoadedSettings>,
    pub storage: Arc<Storage>,
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub audit: AuditLog,
    pub holds: Holds,
    pub secrets: Arc<dyn SecretProtector>,
    pub throttle: Arc<AuthThrottle>,
    pub submitter: Arc<Submitter>,
    pub mailbox_sender: Arc<MailboxSender>,
    pub mail_writer: MailWriter,
    pub deliveries: MailboxDelivery,
    pub mail_watch: Arc<MailWatch>,
    pub quotas: MailboxQuotas,
    pub time_between_mail_checks: Duration,
    pub spam_lessons: SpamLessons,
    pub imports: Arc<Imports>,
    pub gateway: Arc<Gateway>,
    pub bodies: StoredBodies,
    pub verification: Arc<DomainVerification>,
    pub dns: Arc<dyn DnsResolver>,
    pub health: Arc<HealthMonitor>,
    pub metrics: Option<Arc<MetricCatalog>>,
    pub maintenance: Arc<Maintenance>,
    pub bounce_keys: Arc<BounceKeyRotation>,
    pub certificates: Arc<ServedCertificates>,
    pub certificate_orders: Arc<CertificateOrders>,
    pub storage_switch: Arc<dyn StorageSwitch>,
    pub webhook_networks: Arc<WebhookNetworks>,
    pub oidc: Option<Arc<OidcClient>>,
    pub http: HttpClient,
    pub collections: PersonalCollections,
    pub unsubscribe_links: UnsubscribeLinks,
    pub push: Arc<WebPush>,
    pub company_providers: CompanyProviders,
    pub platform_events: PlatformEvents,
    pub client_documents: ClientDocuments,
    pub mail_gate: MailGate,
    pub inbound_changes: Arc<ChangeSignal>,
    pub company_changes: Arc<ChangeSignal>,
    pub content_setting_changes: Arc<ChangeSignal>,
    pub wake_delivery: Wake,
    pub wake_inbound_actions: Wake,
    pub refresh_routes: Wake,
}

pub struct Api {
    services: ApiServices,
    authenticator: Authenticator,
    sessions: Sessions,
    send_budget: SendBudget,
    mail_streams: Arc<MailStreams>,
    new_client_limit: HourlyLimit,
    link_request_limit: HourlyLimit,
    started_at: OffsetDateTime,
}

impl Deref for Api {
    type Target = ApiServices;

    fn deref(&self) -> &ApiServices {
        &self.services
    }
}

impl Api {
    pub fn new(services: ApiServices) -> Arc<Self> {
        let settings = &services.settings.settings;
        let limits = &settings.api;
        let (config, clock) = (services.storage.config.clone(), Arc::clone(&services.clock));
        Arc::new(Self {
            authenticator: Authenticator::new(config.clone(), Arc::clone(&clock), settings),
            sessions: Sessions::new(config, clock, Arc::clone(&services.throttle), limits),
            send_budget: SendBudget::new(limits.max_send_memory),
            mail_streams: Arc::default(),
            new_client_limit: HourlyLimit::new(NEW_CLIENTS_IN_AN_HOUR, TOO_MANY_CLIENTS),
            link_request_limit: HourlyLimit::new(LINK_REQUESTS_IN_AN_HOUR, TOO_MANY_LINK_REQUESTS),
            started_at: services.clock.now(),
            services,
        })
    }

    pub fn settings(&self) -> &Settings {
        &self.services.settings.settings
    }

    pub fn limits(&self) -> &ApiSettings {
        &self.settings().api
    }

    pub fn router(self: Arc<Self>) -> Router {
        let endpoints = Router::new()
            .route("/session", post(sessions::sign_in).delete(sessions::sign_out))
            .route("/session/company", get(external_sign_in::find_company))
            .route("/session/oidc", get(external_sign_in::start))
            .route("/session/oidc/callback", get(external_sign_in::finish))
            .route("/me", get(sessions::me))
            .route("/me/password", post(users::change_own_password))
            .route("/capabilities", get(operations::capabilities))
            .merge(sending::routes())
            .merge(messages::routes())
            .merge(domains::routes())
            .merge(dmarc::routes())
            .merge(suppressions::routes())
            .merge(webhooks::routes())
            .merge(inbound::routes())
            .merge(credentials::routes())
            .merge(mailboxes::routes())
            .merge(mail::routes())
            .merge(gateway::routes())
            .merge(statistics::routes())
            .merge(usage::routes())
            .merge(settings::routes())
            .merge(second_step::routes())
            .merge(own_account::routes())
            .merge(people::routes())
            .merge(identity_provider::routes())
            .merge(groups::routes())
            .merge(policy::routes())
            .merge(protection::routes())
            .merge(compliance::routes())
            .nest("/admin", admin::routes())
            .fallback(unknown_endpoint)
            .method_not_allowed_fallback(unknown_endpoint)
            .layer(from_fn_with_state(Arc::clone(&self), finish));
        Router::new()
            .nest(BASE_PATH, endpoints)
            .nest("/scim/v2", scim::routes())
            .merge(operations::routes())
            .merge(unsubscribe::routes())
            .merge(crate::dav::routes())
            .merge(agents::routes(&self))
            .layer(from_fn(whole_changes::finish_changes))
            .layer(from_fn_with_state(Arc::clone(&self), embedding::answer))
            .with_state(self)
    }

    fn problem_of(&self, error: &ApiError, method: &Method, path: &str) -> Response {
        let request_id = new_request_id();
        self.log_cause(error, method, path, &request_id);
        with_api_headers(error.to_problem(&request_id), request_id)
    }

    fn log_cause(&self, error: &ApiError, method: &Method, path: &str, request_id: &str) {
        let Some(cause) = &error.cause else {
            return;
        };
        let (level, what) = match error.code {
            ErrorCode::NotReady => (LogLevel::Warning, "Storage unavailable"),
            ErrorCode::QueryTooSlow => (LogLevel::Warning, "Read query timed out"),
            _ => (LogLevel::Error, "Unhandled error"),
        };
        let path = path.replace(char::is_control, "?");
        self.log.write(level, LOG_SOURCE, &format!("{what} in {method} {path} ({request_id})"), Some(&**cause));
    }
}

async fn unknown_endpoint(request: Request) -> ApiError {
    ApiError::not_found(format!("No endpoint {} {}.", request.method(), asked_path(&request)))
}

async fn finish(State(api): State<Arc<Api>>, mut request: Request, next: Next) -> Response {
    let request_id = new_request_id();
    let (method, path) = (request.method().clone(), asked_path(&request));
    let matched = request.extensions().get::<MatchedPath>().cloned();
    let notes = Arc::<CallNotes>::default();
    request.extensions_mut().insert(Arc::clone(&notes));
    let mut response = next.run(request).await;
    if let Some(error) = response.extensions_mut().remove::<ApiError>() {
        api.log_cause(&error, &method, &path, &request_id);
        response = error.to_problem(&request_id);
    }

    if let Some(event) = notes.event_of(&method, matched.as_ref(), &path, &response) {
        api.audit.record(event).await;
    }

    with_api_headers(response, request_id)
}

fn with_api_headers(mut response: Response, request_id: String) -> Response {
    let headers = response.headers_mut();
    headers.insert(REQUEST_ID, HeaderValue::try_from(request_id).expect("a request id is plain ASCII"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    response
}

fn asked_path(request: &Request) -> String {
    let original = request.extensions().get::<OriginalUri>().map(|OriginalUri(uri)| uri);
    original.unwrap_or_else(|| request.uri()).path().to_owned()
}

fn new_request_id() -> String {
    let mut bytes = [0; REQUEST_ID_BYTES];
    rand::fill(&mut bytes).expect("the operating system provides random bytes");
    format!("req_{}", hex::encode(&bytes))
}
