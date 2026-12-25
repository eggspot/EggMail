pub mod dashboard;
pub mod pauses;
pub mod policy_host;
pub mod server;
pub mod trusted_proxies;

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::Response;
use axum::routing::get;
use eggmail_core::clock::Clock;
use http::header::{self, HeaderName, HeaderValue};
use http::uri::Authority;
use time::Duration;

use crate::api::call::ClientConnection;
use crate::mail_apps::autodiscover::Autodiscover;
use crate::mail_apps::{autoconfig, autodiscover};
use crate::settings::mail_clients::MailServers;
use dashboard::DashboardFiles;
use policy_host::PolicyHost;

pub const SECURITY_CONTACT_PATH: &str = "/.well-known/security.txt";
const SECURITY_CONTACT_DAYS: i64 = 180;
const HTTPS_ONLY: HeaderValue = HeaderValue::from_static("max-age=31536000");
const CROSS_ORIGIN_OPENER_POLICY: HeaderName = HeaderName::from_static("cross-origin-opener-policy");
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self'; \
    img-src 'self' data: blob:; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; \
    object-src 'none'";

pub struct SiteParts {
    pub api: Router,
    pub dashboard: DashboardFiles,
    pub policy_host: Option<PolicyHost>,
    pub mail_servers: Option<MailServers>,
    pub origin: Option<String>,
    pub clock: Arc<dyn Clock>,
}

pub fn site(parts: SiteParts) -> Router {
    let security_contact = get(security_contact).with_state(parts.clock);
    let dashboard = get(dashboard::answer).with_state(Arc::new(parts.dashboard));
    let [short_path, well_known_path] = autoconfig::PATHS;
    let outlook = Autodiscover { servers: parts.mail_servers.clone(), origin: parts.origin };
    let ask_outlook = || get(autodiscover::answer).post(autodiscover::answer);
    let outlook_setup = autodiscover::PATHS
        .into_iter()
        .fold(Router::new(), |router, path| router.route(path, ask_outlook()))
        .with_state(outlook);
    let mail_app_setup = Router::new()
        .route(short_path, get(autoconfig::answer))
        .route(well_known_path, get(autoconfig::answer))
        .with_state(parts.mail_servers);
    let pages = Router::new()
        .merge(parts.api)
        .merge(mail_app_setup)
        .merge(outlook_setup)
        .route(SECURITY_CONTACT_PATH, security_contact)
        .fallback_service(dashboard)
        .layer(from_fn(add_security_headers));
    match parts.policy_host {
        Some(policy_host) => pages.layer(from_fn_with_state(Arc::new(policy_host), policy_host::answer)),
        None => pages,
    }
}

async fn add_security_headers(request: Request, next: Next) -> Response {
    let is_encrypted = is_encrypted(&request);
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    for (name, value) in [
        (header::CONTENT_SECURITY_POLICY, CONTENT_SECURITY_POLICY),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "no-referrer"),
        (header::X_FRAME_OPTIONS, "DENY"),
        (CROSS_ORIGIN_OPENER_POLICY, "same-origin"),
    ] {
        headers.entry(name).or_insert(HeaderValue::from_static(value));
    }

    if is_encrypted {
        headers.insert(header::STRICT_TRANSPORT_SECURITY, HTTPS_ONLY);
    }

    response
}

pub(crate) fn host_name_of(request: &Request) -> Option<String> {
    let named = |value: &HeaderValue| Some(value.to_str().ok()?.parse::<Authority>().ok()?.host().to_owned());
    let host = request.uri().host().map(str::to_owned);
    let host = host.or_else(|| request.headers().get(header::HOST).and_then(named))?;
    Some(host.trim_end_matches('.').to_ascii_lowercase())
}

fn is_encrypted(request: &Request) -> bool {
    request.extensions().get::<ClientConnection>().is_some_and(|client| client.is_encrypted)
}

async fn security_contact(State(clock): State<Arc<dyn Clock>>) -> String {
    let expires = (clock.now() + Duration::days(SECURITY_CONTACT_DAYS)).date();
    format!(
        "Contact: https://github.com/eggspot/EggMail/security/advisories/new\n\
         Expires: {expires}T00:00:00Z\n\
         Policy: https://github.com/eggspot/EggMail/blob/main/SECURITY.md\n\
         Preferred-Languages: en\n"
    )
}
