use std::fmt;
use std::time::Duration;

use eggmail_http_client::{
    Bytes, HeaderMap, HeaderName, HeaderValue, HttpClient, HttpError, HttpRequest, Method, Reach, StatusCode, Url,
    header,
};
use rmcp::model::{CallToolResult, ContentBlock, JsonObject, ListToolsResult, Tool};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::time::timeout;

use crate::server::{CallContext, ToolHost, ToolsUnavailable};

const PATH: &str = "/mcp";
const PROTOCOL_VERSION_HEADER: HeaderName = HeaderName::from_static("mcp-protocol-version");
const PROTOCOL_VERSION: HeaderValue = HeaderValue::from_static("2025-11-25");
const ACCEPTED: HeaderValue = HeaderValue::from_static("application/json, text/event-stream");
const JSON: HeaderValue = HeaderValue::from_static("application/json");
const LONGEST_CALL: Duration = Duration::from_secs(90);
const MAX_ANSWER_BYTES: usize = 32 * 1024 * 1024;
const CANCELLED: &str = "The call was cancelled.";

#[derive(Debug)]
pub enum RemoteError {
    InvalidServer,
    InvalidKey,
    Unreachable(HttpError),
    TooSlow,
    KeyRefused,
    NoToolsThere,
    Refused(String),
    NotUnderstood,
}

impl fmt::Display for RemoteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidServer => {
                f.write_str("The server must be an http or https address, such as https://mail.example.com.")
            }
            Self::InvalidKey => f.write_str("The agent key is not valid: it holds characters no key has."),
            Self::Unreachable(error) => write!(f, "The mail server cannot be reached: {error}."),
            Self::TooSlow => f.write_str("The mail server did not answer in time."),
            Self::KeyRefused => f.write_str(
                "The mail server refuses the agent key. It may have been revoked: make a new one in the settings of \
                 the webmail.",
            ),
            Self::NoToolsThere => {
                f.write_str("There is no mail server for AI agents at this address, or it is switched off there.")
            }
            Self::Refused(reason) => write!(f, "The mail server refused the call: {reason}"),
            Self::NotUnderstood => f.write_str("The answer of the mail server cannot be understood."),
        }
    }
}

impl std::error::Error for RemoteError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Unreachable(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Deserialize)]
struct Answer {
    result: Option<Value>,
    error: Option<Problem>,
}

#[derive(Deserialize)]
struct Problem {
    message: String,
}

pub struct RemoteServer {
    http: HttpClient,
    endpoint: Url,
    authorization: HeaderValue,
}

impl RemoteServer {
    pub fn new(http: HttpClient, server: &str, key: &str) -> Result<Self, RemoteError> {
        let server = Url::parse(server.trim()).ok().filter(|url| matches!(url.scheme(), "http" | "https"));
        let endpoint = server.and_then(|server| server.join(PATH).ok()).ok_or(RemoteError::InvalidServer)?;
        let key = Some(key.trim()).filter(|key| !key.is_empty()).ok_or(RemoteError::InvalidKey)?;
        let mut authorization =
            HeaderValue::try_from(format!("Bearer {key}")).map_err(|_| RemoteError::InvalidKey)?;
        authorization.set_sensitive(true);
        Ok(Self { http, endpoint, authorization })
    }

    pub async fn list_tools(&self) -> Result<Vec<Tool>, RemoteError> {
        Ok(self.ask::<ListToolsResult>("tools/list", json!({})).await?.tools)
    }

    pub async fn call_tool(&self, name: &str, arguments: JsonObject) -> Result<CallToolResult, RemoteError> {
        self.ask("tools/call", json!({ "name": name, "arguments": arguments })).await
    }

    async fn ask<T: DeserializeOwned>(&self, method: &str, parameters: Value) -> Result<T, RemoteError> {
        let question = json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": parameters });
        let (status, content) = timeout(LONGEST_CALL, self.post(question.to_string().into()))
            .await
            .map_err(|_| RemoteError::TooSlow)?
            .map_err(RemoteError::Unreachable)?;
        match status {
            StatusCode::UNAUTHORIZED => return Err(RemoteError::KeyRefused),
            StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED => return Err(RemoteError::NoToolsThere),
            _ => {}
        }

        let answer: Option<Answer> = serde_json::from_slice(&content).ok();
        match answer {
            Some(Answer { error: Some(problem), .. }) => Err(RemoteError::Refused(problem.message)),
            Some(Answer { result: Some(result), .. }) => {
                serde_json::from_value(result).map_err(|_| RemoteError::NotUnderstood)
            }
            _ if status.is_success() => Err(RemoteError::NotUnderstood),
            _ => Err(RemoteError::Refused(format!("it answered {}.", status.as_u16()))),
        }
    }

    async fn post(&self, body: Bytes) -> Result<(StatusCode, Vec<u8>), HttpError> {
        let headers = HeaderMap::from_iter([
            (header::ACCEPT, ACCEPTED),
            (header::CONTENT_TYPE, JSON),
            (header::AUTHORIZATION, self.authorization.clone()),
            (PROTOCOL_VERSION_HEADER, PROTOCOL_VERSION),
        ]);
        let request =
            HttpRequest { method: Method::POST, url: &self.endpoint, headers, body, reach: Reach::Anywhere };
        let response = self.http.send(request).await?;
        let status = response.status;
        Ok((status, response.body.read(MAX_ANSWER_BYTES).await?.bytes))
    }
}

impl ToolHost for RemoteServer {
    async fn tools(&self, _context: CallContext<'_>) -> Result<Vec<Tool>, ToolsUnavailable> {
        self.list_tools().await.map_err(|error| ToolsUnavailable(error.to_string()))
    }

    async fn call(&self, name: &str, arguments: JsonObject, context: CallContext<'_>) -> CallToolResult {
        let problem = tokio::select! {
            result = self.call_tool(name, arguments) => match result {
                Ok(result) => return result,
                Err(error) => error.to_string(),
            },
            () = context.cancelled.cancelled() => CANCELLED.to_owned(),
        };
        CallToolResult::error(vec![ContentBlock::text(problem)])
    }
}
