use std::time::Duration;

use eggmail_http_client::{HttpClientOptions, Reach};
use eggmail_testkit::{LoopbackHttp, http_response};

use crate::support::{Answers, KEEPS_OPEN, LOOPBACK, client, client_with, get, networks, text_from};

#[tokio::test]
async fn a_connection_is_used_again_once_its_answer_was_read() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let client = client();
    for _ in 0..3 {
        assert_eq!(text_from(&client, &server.url("/")).await, "done");
    }

    assert_eq!((server.connections(), server.call_count()), (1, 3));
}

#[tokio::test]
async fn an_answer_that_was_not_read_to_its_end_closes_the_connection() {
    let server = LoopbackHttp::answering(http_response(200, &"x".repeat(5000))).await;
    let client = client();
    for _ in 0..2 {
        let response = get(&client, &server.url("/"), Reach::Anywhere).await.expect("an answer");
        let content = response.body.read(100).await.expect("a body");
        assert_eq!((content.bytes.len(), content.is_complete), (100, false));
    }

    assert_eq!(server.connections(), 2);
}

#[tokio::test]
async fn a_body_of_exactly_the_limit_is_complete() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let response = get(&client(), &server.url("/"), Reach::Anywhere).await.expect("an answer");
    let content = response.body.read(4).await.expect("a body");
    assert_eq!((content.bytes.as_slice(), content.is_complete), (b"done".as_slice(), true));
}

#[tokio::test]
async fn a_connection_the_server_closed_is_replaced() {
    let closing = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\nConnection: close\r\n\r\ndone";
    let server = LoopbackHttp::answering(closing).await;
    let client = client();
    for _ in 0..3 {
        assert_eq!(text_from(&client, &server.url("/")).await, "done");
    }

    assert_eq!((server.connections(), server.call_count()), (3, 3));
}

#[tokio::test]
async fn an_idle_or_old_connection_is_not_used_again() {
    let short = Duration::from_millis(20);
    let cases = [
        HttpClientOptions { idle_timeout: short, ..Default::default() },
        HttpClientOptions { max_connection_age: short, ..Default::default() },
        HttpClientOptions { max_idle_per_target: 0, ..Default::default() },
    ];
    for options in cases {
        let server = LoopbackHttp::answering(KEEPS_OPEN).await;
        let client = client_with(options, Answers::always(&[LOOPBACK]));
        text_from(&client, &server.url("/")).await;
        tokio::time::sleep(short * 3).await;
        text_from(&client, &server.url("/")).await;
        assert_eq!(server.connections(), 2, "{options:?}");
    }
}

#[tokio::test]
async fn callers_with_another_reach_do_not_share_a_connection() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let client = client();
    for reach in [networks(&["127.0.0.0/8"]), networks(&["127.0.0.1/32"])] {
        let response = get(&client, &server.url("/"), reach).await.expect("an answer");
        response.body.read(1024).await.expect("a body");
    }

    assert_eq!(server.connections(), 2);
    let refused = get(&client, &server.url("/"), Reach::public()).await;
    assert!(refused.is_err());
    assert_eq!((server.connections(), server.call_count()), (2, 2));
}
