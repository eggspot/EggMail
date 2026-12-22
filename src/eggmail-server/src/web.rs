pub mod dashboard;
pub mod pauses;
pub mod policy_host;
pub mod server;

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{Next, from_fn, from_fn_with_state};
use axum::response::Response;
use axum::routing::get;
use eggmail_core::clock::Clock;
use http::header::{self, HeaderName, HeaderValue};
use time::Duration;

use crate::api::call::ClientConnection;
use dashboard::DashboardFiles;
use policy_host::PolicyHost;

pub const SECURITY_CONTACT_PATH: &str = "/.well-known/security.txt";
const SECURITY_CONTACT_DAYS: i64 = 180;
const HTTPS_ONLY: HeaderValue = HeaderValue::from_static("max-age=31536000");
const CROSS_ORIGIN_OPENER_POLICY: HeaderName = HeaderName::from_static("cross-origin-opener-policy");
const CONTENT_SECURITY_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self'; \
    img-src 'self' data:; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'; \
    object-src 'none'";

pub struct SiteParts {
    pub api: Router,
    pub dashboard: DashboardFiles,
    pub policy_host: Option<PolicyHost>,
    pub clock: Arc<dyn Clock>,
}

pub fn site(parts: SiteParts) -> Router {
    let security_contact = get(security_contact).with_state(parts.clock);
    let dashboard = get(dashboard::answer).with_state(Arc::new(parts.dashboard));
    let pages = Router::new()
        .merge(parts.api)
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
