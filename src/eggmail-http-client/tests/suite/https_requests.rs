use std::time::Duration;

use eggmail_core::https::{
    HttpsClient, HttpsError, HttpsMethod, HttpsRequest, HttpsResponse, HttpsUrl, ResponseBody,
};
use eggmail_http_client::{HttpClient, HttpClientOptions, HttpsRequests, Reach};
use eggmail_testkit::{LocalhostTls, LoopbackHttp, http_response};

use crate::support::{Answers, LOOPBACK};

const HOST: &str = "reports.example.test";

async fn post(
    trusted: &LocalhostTls,
    server: &LoopbackHttp,
    reach: Reach,
    max_response_bytes: usize,
) -> Result<HttpsResponse, HttpsError> {
    let resolver = Answers::always(&[LOOPBACK]);
    let options = HttpClientOptions { connect_timeout: Duration::from_secs(1), ..Default::default() };
    let client = HttpClient::start_with_resolver(trusted.trusted_roots(), options, resolver);
    let requests = HttpsRequests::new(client.expect("supported protocol versions"), reach);
    let url = HttpsUrl::parse(&format!("https://{HOST}:{}/report?x=1", server.address.port())).expect("a URL");
    let headers = [("Content-Type", "application/tlsrpt+gzip")];
    let request =
        HttpsRequest { method: HttpsMethod::Post, url: &url, headers: &headers, body: b"report", max_response_bytes };
    requests.send(request).await
}

#[tokio::test]
async fn the_request_reaches_the_server_and_its_answer_comes_back() {
    let tls = LocalhostTls::for_host(HOST);
    let answer = http_response(202, "ok").replace("\r\n\r\n", "\r\nContent-Type: text/plain\r\n\r\n");
    let server = LoopbackHttp::encrypted(&tls, answer).await;
    for (max_response_bytes, body) in [(2, ResponseBody::Complete(b"ok".to_vec())), (1, ResponseBody::TooLarge)] {
        let response = post(&tls, &server, Reach::Anywhere, max_response_bytes).await.expect("an answer");
        assert_eq!(response, HttpsResponse { status: 202, content_type: Some("text/plain".to_owned()), body });
    }

    let call = server.calls().remove(0);
    assert_eq!(call.request_line, "POST /report?x=1 HTTP/1.1");
    assert_eq!(call.header("content-type"), Some("application/tlsrpt+gzip"));
    assert_eq!(call.body, b"report");
}

#[tokio::test]
async fn a_server_on_an_internal_address_is_not_connected_to() {
    let tls = LocalhostTls::for_host(HOST);
    let server = LoopbackHttp::encrypted(&tls, http_response(200, "")).await;
    assert_eq!(post(&tls, &server, Reach::public(), 10).await, Err(HttpsError::NonPublicAddress));
    assert_eq!(server.connections(), 0);
}

#[tokio::test]
async fn a_failure_says_what_kind_it_was() {
    let tls = LocalhostTls::for_host(HOST);
    let cases = [
        (LoopbackHttp::encrypted(LocalhostTls::shared(), "").await, HttpsError::InvalidCertificate),
        (LoopbackHttp::answering("").await, HttpsError::Connection),
        (LoopbackHttp::encrypted(&tls, "nonsense\r\n\r\n").await, HttpsError::InvalidResponse),
    ];
    for (server, expected) in cases {
        assert_eq!(post(&tls, &server, Reach::Anywhere, 10).await, Err(expected));
    }
}
