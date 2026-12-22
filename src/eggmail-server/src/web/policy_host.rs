use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::StorageError;
use eggmail_storage::stores::config::ConfigStore;
use http::header::{self, HeaderValue};
use http::uri::Authority;
use http::{Method, StatusCode};
use time::OffsetDateTime;
use tokio::sync::Mutex;

use super::{HTTPS_ONLY, is_encrypted};
use crate::domains::mta_sts_policy::{HOST_PREFIX, MtaStsPolicy, PATH};

const NAMES_LIFETIME: Duration = Duration::from_secs(30);
const CHALLENGES: &str = "/.well-known/acme-challenge/";
const PROBES: [&str; 2] = ["/healthz", "/readyz"];

struct RegisteredNames {
    names: HashSet<String>,
    loaded_at: OffsetDateTime,
}

pub struct PolicyHost {
    policy: Bytes,
    config: ConfigStore,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    registered: Mutex<Option<RegisteredNames>>,
}

impl PolicyHost {
    pub fn new(policy: &MtaStsPolicy, config: ConfigStore, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        Self { policy: policy.text().into(), config, clock, log, registered: Mutex::const_new(None) }
    }

    async fn is_registered(&self, domain: &str) -> Result<bool, StorageError> {
        let mut registered = self.registered.lock().await;
        let now = self.clock.now();
        let fresh = registered.as_ref().filter(|known| now - known.loaded_at < NAMES_LIFETIME);
        if let Some(known) = fresh {
            return Ok(known.names.contains(domain));
        }

        let domains = self.config.domains(None).await?;
        let names: HashSet<_> = domains.into_iter().map(|domain| domain.name.to_ascii_lowercase()).collect();
        let is_registered = names.contains(domain);
        *registered = Some(RegisteredNames { names, loaded_at: now });
        Ok(is_registered)
    }

    fn policy_answer(&self, method: &Method) -> Response {
        if !matches!(*method, Method::GET | Method::HEAD) {
            return (StatusCode::METHOD_NOT_ALLOWED, [(header::ALLOW, "GET, HEAD")]).into_response();
        }

        let headers = [
            (header::CONTENT_TYPE, "text/plain; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::CACHE_CONTROL, "public, max-age=300"),
        ];
        (headers, self.policy.clone()).into_response()
    }
}

pub(super) async fn answer(State(host): State<Arc<PolicyHost>>, request: Request, next: Next) -> Response {
    let path = request.uri().path();
    let is_for_everyone = PROBES.contains(&path) || path.starts_with(CHALLENGES);
    let Some(domain) = policy_domain_of(&request).filter(|_| !is_for_everyone) else {
        return next.run(request).await;
    };
    let mut response = match host.is_registered(&domain).await {
        Ok(true) if path == PATH => host.policy_answer(request.method()),
        Ok(false) if path != PATH => return next.run(request).await,
        Ok(_) => StatusCode::NOT_FOUND.into_response(),
        Err(error) => {
            let message = "could not read the domains to answer a request for an MTA-STS policy";
            host.log.write(LogLevel::Warning, "mta-sts", message, Some(&error));
            (StatusCode::SERVICE_UNAVAILABLE, [(header::RETRY_AFTER, "5")]).into_response()
        }
    };
    if is_encrypted(&request) {
        response.headers_mut().insert(header::STRICT_TRANSPORT_SECURITY, HTTPS_ONLY);
    }

    response
}

fn policy_domain_of(request: &Request) -> Option<String> {
    let named = |value: &HeaderValue| Some(value.to_str().ok()?.parse::<Authority>().ok()?.host().to_owned());
    let host = request.uri().host().map(str::to_owned);
    let host = host.or_else(|| request.headers().get(header::HOST).and_then(named))?;
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    host.strip_prefix(HOST_PREFIX).filter(|domain| !domain.is_empty()).map(str::to_owned)
}
