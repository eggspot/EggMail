use eggmail_http_client::{HttpClient, HttpClientOptions};
use eggmail_mcp::remote::{RemoteError, RemoteServer};
use eggmail_mcp::server::{CallContext, ToolHost as _};
use eggmail_mcp::{CancellationToken, JsonObject};
use eggmail_testkit::{LoopbackHttp, http_response};
use rustls::RootCertStore;
use serde_json::{Value, json};

const KEY: &str = "egmk_AAAAAAAA_secret";

fn client() -> HttpClient {
    HttpClient::start(RootCertStore::empty(), HttpClientOptions::default()).expect("supported protocol versions")
}

fn remote(server: &LoopbackHttp) -> RemoteServer {
    RemoteServer::new(client(), &server.url("/"), KEY).expect("a server and a key")
}

fn arguments(value: &Value) -> JsonObject {
    value.as_object().expect("an object").clone()
}

#[tokio::test]
async fn a_tool_is_called_with_the_key_and_its_result_comes_back() {
    let result = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "result": { "content": [{ "type": "text", "text": "done" }], "isError": false },
    });
    let server = LoopbackHttp::answering(http_response(200, &result.to_string())).await;
    let called = remote(&server).call_tool("read_thread", arguments(&json!({ "thread_id": "x" }))).await;
    let called = called.expect("the call is answered");
    let text = called.content[0].as_text().map(|content| content.text.as_str());
    assert_eq!((text, called.is_error), (Some("done"), Some(false)));

    let received = server.calls().remove(0);
    assert!(received.request_line.starts_with("POST /mcp "), "{}", received.request_line);
    assert_eq!(received.header("Authorization"), Some(format!("Bearer {KEY}").as_str()));
    assert_eq!(received.header("Accept"), Some("application/json, text/event-stream"));
    let question: Value = serde_json::from_slice(&received.body).expect("a JSON body");
    assert_eq!(question["method"], "tools/call");
    assert_eq!(question["params"], json!({ "name": "read_thread", "arguments": { "thread_id": "x" } }));
}

#[tokio::test]
async fn a_refusal_says_what_to_do() {
    let problem = json!({ "jsonrpc": "2.0", "id": 1, "error": { "code": -32603, "message": "storage is away" } });
    for (status, body, expected) in [
        (401, String::new(), "revoked"),
        (404, String::new(), "no mail server for AI agents"),
        (200, problem.to_string(), "storage is away"),
        (503, String::new(), "503"),
        (200, "<html>".to_owned(), "cannot be understood"),
        (200, r#"{"jsonrpc":"2.0","id":1,"result":7}"#.to_owned(), "cannot be understood"),
    ] {
        let server = LoopbackHttp::answering(http_response(status, &body)).await;
        let error = remote(&server).list_tools().await.expect_err("a refusal").to_string();
        assert!(error.contains(expected), "{status} {body}: {error}");
        assert!(!error.contains(KEY), "{error}");
    }
}

#[tokio::test]
async fn a_client_of_the_command_sees_a_failure_as_the_result_of_its_call() {
    let server = LoopbackHttp::answering(http_response(401, "")).await;
    let cancelled = CancellationToken::new();
    let context = CallContext { parts: None, cancelled: &cancelled };
    let called = remote(&server).call("list_mailboxes", JsonObject::new(), context).await;
    assert_eq!(called.is_error, Some(true));

    cancelled.cancel();
    let silent = LoopbackHttp::answering_later(|_| std::future::pending()).await;
    let context = CallContext { parts: None, cancelled: &cancelled };
    let called = remote(&silent).call("list_mailboxes", JsonObject::new(), context).await;
    let text = called.content[0].as_text().map(|content| content.text.clone()).unwrap_or_default();
    assert!(text.contains("cancelled"), "{text}");
}

#[tokio::test]
async fn an_address_or_a_key_that_cannot_work_is_refused_at_once() {
    for server in ["", "mail.example.com", "ftp://mail.example.com", "https://"] {
        let refused = RemoteServer::new(client(), server, KEY);
        assert!(matches!(refused.err(), Some(RemoteError::InvalidServer)), "{server}");
    }

    for key in ["", "  ", "two\nlines"] {
        let refused = RemoteServer::new(client(), "https://mail.example.com", key);
        assert!(matches!(refused.err(), Some(RemoteError::InvalidKey)), "{key:?}");
    }
}
