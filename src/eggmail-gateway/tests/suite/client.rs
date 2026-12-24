use std::time::Duration;

use eggmail_gateway::client::{GatewayClient, GatewayError, LinkState};
use eggmail_gateway::links::{HandlingReport, LinkDetails, LinkRequest};
use eggmail_http_client::{HttpClient, HttpClientOptions};
use eggmail_testkit::{LoopbackHttp, http_response};
use rustls::RootCertStore;
use serde_json::{Value, json};
use uuid::uuid;

use crate::held_mail::held;

const SECRET: &str = "egml_AAAAAAAA_secret";
const NO_WAIT: Duration = Duration::ZERO;
const PLENTY: usize = 1024 * 1024;

fn client(server: &str) -> Result<GatewayClient, GatewayError> {
    let http = HttpClient::start(RootCertStore::empty(), HttpClientOptions::default()).expect("TLS can be set up");
    GatewayClient::new(http, server, SECRET)
}

fn gateway(server: &LoopbackHttp) -> GatewayClient {
    client(&server.url("/")).expect("a server and a secret")
}

fn mail_answer(body: &[u8]) -> Vec<u8> {
    let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
    [head.as_bytes(), body].concat()
}

fn details() -> LinkDetails {
    LinkDetails {
        id: uuid!("0199e3a0-7c00-7000-8000-000000000001"),
        name: "Laptop".to_owned(),
        domain: "example.com".to_owned(),
        is_shared: true,
        addresses: vec!["anna@example.com".to_owned()],
        submission_host: "mail.example.com".to_owned(),
        submission_port: 465,
    }
}

#[tokio::test]
async fn a_link_is_asked_for_with_the_digest_of_its_secret() {
    let requested = json!({
        "code": "BCDF-GHJK",
        "approvalUrl": "https://mail.example.com/mail/connect-server?code=BCDF-GHJK",
        "expiresAt": "2026-10-12T12:40:00.000Z",
    });
    let server = LoopbackHttp::answering(http_response(201, &requested.to_string())).await;
    let request = LinkRequest { name: "Laptop".to_owned(), secret_digest: "00ff".to_owned() };
    let answer = gateway(&server).request_link(&request).await.expect("the request is taken");
    assert_eq!(answer.code, "BCDF-GHJK");

    let received = server.calls().remove(0);
    assert!(received.request_line.starts_with("POST /api/v1/gateway/link-requests "), "{}", received.request_line);
    let body: Value = serde_json::from_slice(&received.body).expect("a JSON body");
    assert_eq!(body, json!({ "name": "Laptop", "secretDigest": "00ff" }));
}

#[tokio::test]
async fn a_link_waits_until_a_person_approves_it() {
    let linked = serde_json::to_string(&details()).expect("details are JSON");
    for (status, body, expected) in
        [(202, "{}", LinkState::Waiting), (200, linked.as_str(), LinkState::Linked(details()))]
    {
        let server = LoopbackHttp::answering(http_response(status, body)).await;
        assert_eq!(gateway(&server).link().await.expect("answered"), expected);
        let received = server.calls().remove(0);
        assert_eq!(received.header("Authorization"), Some(format!("Bearer {SECRET}").as_str()));
    }
}

#[tokio::test]
async fn the_next_message_comes_with_its_envelope() {
    let mail = held(b"Subject: Hello\r\n\r\nHello\r\n");
    let answer = mail_answer(&mail.to_bytes());
    let server = LoopbackHttp::answering_with_bytes({
        let answer = answer.clone();
        move |_| answer.clone()
    })
    .await;
    let handed = gateway(&server).next_mail(Duration::from_secs(50), PLENTY).await.expect("answered");
    let handed = handed.expect("a message");
    assert_eq!((handed.mail, handed.is_complete), (mail.clone(), true));
    let request_line = server.calls().remove(0).request_line;
    assert!(request_line.starts_with("GET /api/v1/gateway/mail?wait=50 "), "{request_line}");

    let too_big = LoopbackHttp::answering_with_bytes(move |_| answer.clone()).await;
    let handed = gateway(&too_big).next_mail(NO_WAIT, mail.to_bytes().len() - 1).await.expect("answered");
    let handed = handed.expect("a message");
    assert_eq!((handed.mail.envelope, handed.is_complete), (mail.envelope, false));

    let nothing = LoopbackHttp::answering(http_response(204, "")).await;
    assert_eq!(gateway(&nothing).next_mail(NO_WAIT, PLENTY).await.expect("answered"), None);
}

#[tokio::test]
async fn the_gateway_says_whether_a_message_was_still_this_servers_to_report() {
    let id = held(b"").envelope.id;
    for (status, expected) in [(204, true), (404, false), (409, false)] {
        let server = LoopbackHttp::answering(http_response(status, "")).await;
        let report = HandlingReport::later("the mailbox is full");
        assert_eq!(gateway(&server).report(id, &report).await.expect("answered"), expected, "{status}");
        let received = server.calls().remove(0);
        let line = "POST /api/v1/gateway/mail/0199e3a07c0070008000000000000001/outcome ";
        assert!(received.request_line.starts_with(line), "{}", received.request_line);
        let body: Value = serde_json::from_slice(&received.body).expect("a JSON body");
        assert_eq!(body, json!({ "outcome": "later", "reason": "the mailbox is full" }));
    }
}

#[tokio::test]
async fn a_refusal_says_what_to_do() {
    let problem = json!({ "code": "not_ready", "detail": "The server is moving its data." }).to_string();
    for (status, body, expected) in [
        (401, "", "the link was ended"),
        (404, "", "no gateway"),
        (405, "", "no gateway"),
        (503, problem.as_str(), "moving its data"),
        (500, "<html>", "500"),
        (200, "<html>", "cannot be understood"),
    ] {
        let server = LoopbackHttp::answering(http_response(status, body)).await;
        let error = gateway(&server).link().await.expect_err("a refusal").to_string();
        assert!(error.contains(expected), "{status} {body}: {error}");
        assert!(!error.contains(SECRET), "{error}");
    }
}

#[tokio::test]
async fn an_address_that_cannot_work_is_refused_at_once() {
    for server in ["", "mail.example.com", "ftp://mail.example.com", "https://"] {
        assert!(matches!(client(server).err(), Some(GatewayError::InvalidServer)), "{server}");
    }
}
