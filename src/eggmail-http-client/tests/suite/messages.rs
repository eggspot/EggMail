use eggmail_http_client::{
    Bytes, HeaderMap, HeaderName, HeaderValue, HttpError, HttpRequest, Method, Reach, StatusCode,
};
use eggmail_testkit::{LoopbackHttp, http_response};

use crate::support::{KEEPS_OPEN, client, get, url};

#[tokio::test]
async fn the_request_carries_the_given_headers_and_nothing_about_this_server() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let address = url(&server.url("/hook/%E2%9C%93?x=1&y=2#part"));
    let mut headers = HeaderMap::new();
    headers.insert(HeaderName::from_static("webhook-id"), HeaderValue::from_static("evt_1"));
    let request = HttpRequest {
        method: Method::POST,
        url: &address,
        headers,
        body: Bytes::from_static(b"payload"),
        reach: Reach::Anywhere,
    };
    let response = client().send(request).await.expect("an answer");
    assert_eq!(response.status, StatusCode::OK);
    let call = server.calls().remove(0);
    assert_eq!(call.request_line, "POST /hook/%E2%9C%93?x=1&y=2 HTTP/1.1");
    assert_eq!(call.body, b"payload");
    assert_eq!(call.header("host"), Some(server.address.to_string().as_str()));
    let mut names: Vec<String> = call.headers.iter().map(|(name, _)| name.to_ascii_lowercase()).collect();
    names.sort_unstable();
    assert_eq!(names, ["content-length", "host", "webhook-id"]);
}

#[tokio::test]
async fn a_redirect_is_an_answer_like_any_other() {
    let target = LoopbackHttp::answering(KEEPS_OPEN).await;
    for status in [301, 302, 303, 307, 308] {
        let answer = format!("HTTP/1.1 {status} Moved\r\nLocation: {}\r\nContent-Length: 0\r\n\r\n", target.url("/"));
        let server = LoopbackHttp::answering(answer).await;
        let response = get(&client(), &server.url("/"), Reach::Anywhere).await.expect("an answer");
        assert_eq!(response.status.as_u16(), status);
        assert_eq!(response.header("location"), Some(target.url("/").as_str()));
        assert_eq!(server.call_count(), 1);
    }

    assert_eq!(target.connections(), 0);
}

#[tokio::test]
async fn cookies_are_not_sent_back() {
    let server = LoopbackHttp::answering("HTTP/1.1 200 OK\r\nSet-Cookie: a=b\r\nContent-Length: 0\r\n\r\n").await;
    let client = client();
    for _ in 0..2 {
        let response = get(&client, &server.url("/"), Reach::Anywhere).await.expect("an answer");
        response.body.read(1).await.expect("a body");
    }

    assert!(server.calls().iter().all(|call| call.header("cookie").is_none()));
}

#[tokio::test]
async fn a_chunked_body_arrives_whole() {
    let answer = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n";
    let server = LoopbackHttp::answering(answer).await;
    let response = get(&client(), &server.url("/"), Reach::Anywhere).await.expect("an answer");
    assert_eq!(response.body.read(100).await.expect("a body").bytes, b"abcde");
}

#[tokio::test]
async fn an_answer_that_is_not_http_or_has_too_large_a_head_is_invalid() {
    let cases = [
        "SSH-2.0-OpenSSH_9.9\r\n\r\n".to_owned(),
        http_response(200, "").replace("\r\n\r\n", &format!("\r\nX-Filler: {}\r\n\r\n", "x".repeat(40_000))),
    ];
    for answer in cases {
        let server = LoopbackHttp::answering(answer).await;
        let error = get(&client(), &server.url("/"), Reach::Anywhere).await.err().expect("a refused answer");
        assert!(error.is_invalid_response(), "{error}");
    }
}

#[tokio::test]
async fn a_body_that_ends_early_is_a_broken_exchange() {
    let answer = "HTTP/1.1 200 OK\r\nContent-Length: 100\r\nConnection: close\r\n\r\nshort";
    let server = LoopbackHttp::answering(answer).await;
    let response = get(&client(), &server.url("/"), Reach::Anywhere).await.expect("an answer");
    assert!(matches!(response.body.read(1000).await, Err(HttpError::Broken(_))));
}
