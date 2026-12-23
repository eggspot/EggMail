use std::sync::Arc;

use axum::Extension;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::{IntoResponse as _, Response};
use eggmail_mcp::endpoint::{EndpointOptions, McpEndpoint};
use eggmail_mcp::server::{CallContext, ToolHost, ToolsUnavailable};
use eggmail_mcp::tools::MailTool;
use eggmail_mcp::{CallToolResult, ContentBlock, JsonObject, Tool};
use http::{HeaderMap, HeaderValue, StatusCode, header};

use super::AgentCall;
use super::oauth::SCOPE;
use super::oauth::metadata::RESOURCE_METADATA_PATH;
use crate::api::Api;
use crate::api::authentication::AgentCaller;
use crate::api::call::ClientConnection;
use crate::api::errors::{ApiError, ErrorCode};
use crate::api::json::declared_length;
use crate::api::send_budget::Reservation;

const LARGE_REQUEST_BYTES: u64 = 64 * 1024;
const NOT_IDENTIFIED: &str = "The call names no AI connection.";
const NO_STORE: HeaderValue = HeaderValue::from_static("no-store");

pub type AgentEndpoint = McpEndpoint<AgentTools>;

pub struct AgentTools(Arc<Api>);

pub fn tools_of(api: &Arc<Api>) -> AgentEndpoint {
    let options = EndpointOptions {
        allowed_origin: api.settings().dashboard.public_origin(),
        max_request_bytes: api.limits().max_send_body_size,
    };
    McpEndpoint::new(Arc::new(AgentTools(Arc::clone(api))), options)
}

pub async fn answer(
    State(api): State<Arc<Api>>,
    Extension(tools): Extension<Arc<AgentEndpoint>>,
    mut request: Request,
) -> Response {
    if !api.settings().mcp.enabled {
        return StatusCode::NOT_FOUND.into_response();
    }

    let caller = api.authenticator.agent(request.headers()).await;
    let admitted = caller.and_then(|caller| Ok((caller, reserve(&api, request.headers())?)));
    let (caller, _reservation) = match admitted {
        Ok(admitted) => admitted,
        Err(error) => return refusal(&api, &error, &request),
    };
    request.extensions_mut().insert(caller);
    let mut response = tools.answer(request).await.map(Body::new);
    response.headers_mut().insert(header::CACHE_CONTROL, NO_STORE);
    response
}

fn reserve<'a>(api: &'a Api, headers: &HeaderMap) -> Result<Option<Reservation<'a>>, ApiError> {
    let largest = api.limits().max_send_body_size as u64;
    let length = declared_length(headers).unwrap_or(largest).min(largest);
    if length < LARGE_REQUEST_BYTES { Ok(None) } else { api.send_budget.reserve(length).map(Some) }
}

fn refusal(api: &Api, error: &ApiError, request: &Request) -> Response {
    let mut response = api.problem_of(error, request.method(), request.uri().path());
    if error.code == ErrorCode::Unauthorized
        && let Some(origin) = api.settings().dashboard.public_origin()
    {
        let problem =
            if request.headers().contains_key(header::AUTHORIZATION) { "error=\"invalid_token\", " } else { "" };
        let challenge =
            format!("Bearer {problem}resource_metadata=\"{origin}{RESOURCE_METADATA_PATH}\", scope=\"{SCOPE}\"");
        if let Ok(challenge) = HeaderValue::try_from(challenge) {
            response.headers_mut().insert(header::WWW_AUTHENTICATE, challenge);
        }
    }

    response
}

fn caller_in<'c>(context: &CallContext<'c>) -> Option<&'c AgentCaller> {
    context.parts?.extensions.get::<AgentCaller>()
}

impl ToolHost for AgentTools {
    async fn tools(&self, context: CallContext<'_>) -> Result<Vec<Tool>, ToolsUnavailable> {
        let caller = caller_in(&context).ok_or_else(|| ToolsUnavailable(NOT_IDENTIFIED.to_owned()))?;
        let is_allowed = |tool: &MailTool| caller.check_use_of(*tool).is_ok();
        Ok(MailTool::ALL.into_iter().filter(is_allowed).map(MailTool::definition).collect())
    }

    async fn call(&self, name: &str, arguments: JsonObject, context: CallContext<'_>) -> CallToolResult {
        let refuse = |reason: String| CallToolResult::error(vec![ContentBlock::text(reason)]);
        let Some(caller) = caller_in(&context) else {
            return refuse(NOT_IDENTIFIED.to_owned());
        };
        let Some(tool) = MailTool::of_name(name) else {
            return refuse("There is no such tool.".to_owned());
        };
        let client = context.parts.and_then(|parts| parts.extensions.get::<ClientConnection>());
        let remote_address = client.map(|client| client.address.to_string());
        AgentCall::new(&self.0, caller.clone(), remote_address, context.cancelled).run(tool, arguments).await
    }
}
