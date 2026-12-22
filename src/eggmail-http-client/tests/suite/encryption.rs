use std::time::Duration;

use eggmail_http_client::{HttpClient, HttpClientOptions, HttpError, Reach};
use eggmail_testkit::{LocalhostTls, LoopbackHttp};
use rustls::RootCertStore;
use tokio::net::TcpListener;

use crate::support::{Answers, KEEPS_OPEN, LOOPBACK, client, client_with, get, text_from};

#[tokio::test]
async fn an_https_server_is_called_when_its_certificate_is_valid_for_the_host() {
    let server = LoopbackHttp::encrypted(LocalhostTls::shared(), KEEPS_OPEN).await;
    let address = format!("https://localhost:{}/", server.address.port());
    assert_eq!(text_from(&client(), &address).await, "done");
}

#[tokio::test]
async fn a_certificate_for_another_host_or_from_an_unknown_authority_is_refused() {
    let server = LoopbackHttp::encrypted(LocalhostTls::shared(), KEEPS_OPEN).await;
    let port = server.address.port();
    let resolver = Answers::always(&[LOOPBACK]);
    let distrusting =
        HttpClient::start_with_resolver(RootCertStore::empty(), HttpClientOptions::default(), resolver);
    let distrusting = distrusting.expect("supported protocol versions");
    let cases = [
        (client(), format!("https://other.example.test:{port}/")),
        (client(), format!("https://127.0.0.1:{port}/")),
        (distrusting, format!("https://localhost:{port}/")),
    ];
    for (client, address) in cases {
        let error = get(&client, &address, Reach::Anywhere).await.err().expect("a refused certificate");
        assert!(error.is_certificate_refused(), "{address}: {error}");
    }

    assert_eq!(server.call_count(), 0);
}

#[tokio::test]
async fn a_server_without_tls_or_that_never_answers_the_handshake_fails() {
    let plain = LoopbackHttp::answering(KEEPS_OPEN).await;
    let address = format!("https://localhost:{}/", plain.address.port());
    let silent = TcpListener::bind((LOOPBACK, 0)).await.expect("a free port");
    let silent_address = format!("https://localhost:{}/", silent.local_addr().expect("bound").port());
    let options = HttpClientOptions { connect_timeout: Duration::from_millis(300), ..Default::default() };
    let client = client_with(options, Answers::always(&[LOOPBACK]));
    let error = get(&client, &silent_address, Reach::Anywhere).await.err().expect("no handshake");
    assert!(error.is_timeout(), "{error}");
    let error = get(&client, &address, Reach::Anywhere).await.err().expect("no handshake");
    assert!(matches!(error, HttpError::HandshakeFailed(_)) && !error.is_certificate_refused(), "{error}");
}
