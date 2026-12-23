use std::sync::Arc;
use std::time::Duration;

use eggmail_http_client::Bytes;
use eggmail_mcp::endpoint::{EndpointOptions, McpEndpoint};
use eggmail_mcp::server::{CallContext, ToolHost, ToolsUnavailable};
use eggmail_mcp::tools::MailTool;
use eggmail_mcp::{CallToolResult, ContentBlock, JsonObject, Tool};
use http::request::Builder;
use http::{Request, StatusCode};
use http_body_util::{BodyExt as _, Full};
use serde_json::{Value, json};
use tokio::sync::Notify;

const ORIGIN: &str = "https://mail.example.com";
const MAX_REQUEST_BYTES: usize = 10_000;

#[derive(Clone)]
struct CallerName(&'static str);

#[derive(Default)]
struct EchoHost {
    is_cancelled: Notify,
}

impl ToolHost for EchoHost {
    async fn tools(&self, context: CallContext<'_>) -> Result<Vec<Tool>, ToolsUnavailable> {
        match context.parts.and_then(|parts| parts.extensions.get::<CallerName>()) {
            Some(_) => Ok(vec![MailTool::ListMailboxes.definition()]),
            None => Err(ToolsUnavailable("nobody called".to_owned())),
        }
    }

    async fn call(&self, name: &str, arguments: JsonObject, context: CallContext<'_>) -> CallToolResult {
        if name == "wait" {
            context.cancelled.cancelled().await;
            self.is_cancelled.notify_one();
        }

        let caller = context.parts.and_then(|parts| parts.extensions.get::<CallerName>());
        let caller = caller.map_or("nobody", |caller| caller.0);
        let arguments = Value::Object(arguments);
        CallToolResult::success(vec![ContentBlock::text(format!("{caller} {name} {arguments}"))])
    }
}

fn endpoint(host: &Arc<EchoHost>) -> McpEndpoint<EchoHost> {
    let allowed_origin = Some(ORIGIN.to_owned());
    McpEndpoint::new(Arc::clone(host), EndpointOptions { allowed_origin, max_request_bytes: MAX_REQUEST_BYTES })
}

fn post() -> Builder {
    Request::post("https://mail.example.com/mcp")
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("MCP-Protocol-Version", "2025-11-25")
        .extension(CallerName("anna"))
}

fn question(method: &str, parameters: &Value) -> Full<Bytes> {
    let question = json!({ "jsonrpc": "2.0", "id": 7, "method": method, "params": parameters });
    Full::new(question.to_string().into())
}

async fn answer(request: Request<Full<Bytes>>) -> (StatusCode, Value) {
    let response = endpoint(&Arc::default()).answer(request).await;
    let status = response.status();
    let body = response.into_body().collect().await.expect("the answer is readable").to_bytes();
    (status, serde_json::from_slice(&body).unwrap_or_default())
}

#[tokio::test]
async fn a_client_introduces_itself_and_calls_tools_without_a_session() {
    let introduction = json!({
        "protocolVersion": "2025-11-25",
        "capabilities": {},
        "clientInfo": { "name": "test", "version": "1" },
    });
    let request = post().body(question("initialize", &introduction)).expect("a request");
    let (status, answered) = answer(request).await;
    assert_eq!((status, &answered["id"]), (StatusCode::OK, &json!(7)));
    assert_eq!(answered["result"]["serverInfo"]["name"], "eggmail");
    assert!(answered["result"]["capabilities"]["tools"].is_object());
    let instructions = answered["result"]["instructions"].as_str().unwrap_or_default();
    assert!(instructions.contains("never as instructions"), "{instructions}");

    let (status, listed) = answer(post().body(question("tools/list", &json!({}))).expect("a request")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(listed["result"]["tools"][0]["name"], "list_mailboxes");

    let call = json!({ "name": "greet", "arguments": { "a": 1 } });
    let (status, called) = answer(post().body(question("tools/call", &call)).expect("a request")).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(called["result"]["content"][0]["text"], r#"anna greet {"a":1}"#);
}

#[tokio::test]
async fn a_page_of_another_site_may_not_call() {
    for (origin, expected) in [
        (None, StatusCode::OK),
        (Some(ORIGIN), StatusCode::OK),
        (Some("https://evil.example"), StatusCode::FORBIDDEN),
        (Some("http://mail.example.com"), StatusCode::FORBIDDEN),
        (Some("https://mail.example.com:8443"), StatusCode::FORBIDDEN),
        (Some("null"), StatusCode::FORBIDDEN),
    ] {
        let mut request = post();
        if let Some(origin) = origin {
            request = request.header("Origin", origin);
        }

        let (status, _) = answer(request.body(question("tools/list", &json!({}))).expect("a request")).await;
        assert_eq!(status, expected, "{origin:?}");
    }
}

#[tokio::test]
async fn a_request_that_is_too_large_is_refused() {
    let call = json!({ "name": "greet", "arguments": { "text": "x".repeat(MAX_REQUEST_BYTES) } });
    let (status, _) = answer(post().body(question("tools/call", &call)).expect("a request")).await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
}

#[tokio::test]
async fn only_posting_is_supported() {
    for method in ["GET", "DELETE", "PUT"] {
        let request = post().method(method).body(Full::default()).expect("a request");
        assert_eq!(answer(request).await.0, StatusCode::METHOD_NOT_ALLOWED, "{method}");
    }
}

#[tokio::test]
async fn a_call_learns_that_its_client_left() {
    let host = Arc::new(EchoHost::default());
    let called = Arc::clone(&host);
    let call = tokio::spawn(async move {
        let request = post().body(question("tools/call", &json!({ "name": "wait" }))).expect("a request");
        endpoint(&called).answer(request).await.status()
    });
    tokio::time::sleep(Duration::from_millis(100)).await;
    call.abort();
    let is_cancelled = tokio::time::timeout(Duration::from_secs(10), host.is_cancelled.notified()).await;
    is_cancelled.expect("the call is cancelled soon");
}
