pub mod clients;
pub mod metadata;
pub mod registration;
pub mod request;
pub mod tokens;

use std::sync::Arc;

use axum::Router;
use axum::extract::{Request, State};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::Response;
use axum::routing::{get, post};
use http::{HeaderValue, StatusCode, header};
use serde::Serialize;

use crate::api::Api;
use crate::api::answers::{self, Answer};
use crate::api::call::Call;
use crate::api::errors::ApiError;
use crate::api::external_sign_in::redirect;
use request::AuthorizationRequest;

pub const SCOPE: &str = "mail";
const CONSENT_PAGE: &str = "/mail/connect-ai";
const NO_STORE: HeaderValue = HeaderValue::from_static("no-store");

pub struct Site {
    pub origin: String,
    pub mcp_url: String,
}

impl Site {
    pub fn of(api: &Api) -> Result<Self, ApiError> {
        let settings = api.settings();
        let (origin, mcp_url) = (settings.dashboard.public_origin(), settings.mcp_url());
        match (origin, mcp_url) {
            (Some(origin), Some(mcp_url)) => Ok(Self { origin, mcp_url }),
            _ => Err(ApiError::not_found("Signing in AI connections is not set up: Dashboard:PublicUrl is missing.")),
        }
    }

    pub fn is_resource(&self, resource: Option<&str>) -> bool {
        let is_known = |resource: &str| [&self.mcp_url, &self.origin].iter().any(|known| *known == resource);
        resource.is_none_or(|resource| is_known(resource.trim_end_matches('/')))
    }
}

#[derive(Serialize)]
struct RefusalAnswer<'a> {
    error: &'a str,
    error_description: &'a str,
}

pub fn refuse(error: &str, description: &str) -> Answer {
    let answer = RefusalAnswer { error, error_description: description };
    Ok(answers::json(StatusCode::BAD_REQUEST, &answer))
}

pub fn routes(api: &Arc<Api>) -> Router<Arc<Api>> {
    Router::new()
        .route("/.well-known/oauth-protected-resource", get(metadata::of_resource))
        .route("/.well-known/oauth-protected-resource/mcp", get(metadata::of_resource))
        .route("/.well-known/oauth-authorization-server", get(metadata::of_server))
        .route("/oauth/authorize", get(authorize))
        .route("/oauth/token", post(tokens::exchange))
        .route("/oauth/register", post(registration::register))
        .route("/oauth/revoke", post(tokens::revoke))
        .layer(from_fn_with_state(Arc::clone(api), finish))
}

async fn finish(State(api): State<Arc<Api>>, request: Request, next: Next) -> Response {
    let (method, path) = (request.method().clone(), request.uri().path().to_owned());
    let mut response = next.run(request).await;
    if let Some(error) = response.extensions_mut().remove::<ApiError>() {
        return api.problem_of(&error, &method, &path);
    }

    response.headers_mut().insert(header::CACHE_CONTROL, NO_STORE);
    response
}

async fn authorize(call: Call) -> Answer {
    let page = match AuthorizationRequest::read(&call).await? {
        Ok(_) => format!("{CONSENT_PAGE}?{}", call.parts.uri.query().unwrap_or_default()),
        Err(problem) => format!("{CONSENT_PAGE}?problem={}", problem.name()),
    };
    redirect(&page, Vec::new())
}
