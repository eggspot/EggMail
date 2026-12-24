use std::net::IpAddr;
use std::time::Duration;

use eggmail_http_client::{HttpClient, HttpClientOptions, HttpError, Reach};
use eggmail_testkit::LoopbackHttp;

use crate::support::{Answers, KEEPS_OPEN, LOOPBACK, client, client_with, get, networks};

fn addresses(texts: &[&str]) -> Vec<IpAddr> {
    texts.iter().map(|text| text.parse().expect("an address")).collect()
}

async fn refused(client: &HttpClient, address: &str, reach: Reach) -> bool {
    matches!(get(client, address, reach).await, Err(HttpError::AddressRefused))
}

#[tokio::test]
async fn an_internal_address_in_the_url_is_never_connected_to() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let client = client_with(HttpClientOptions::default(), Answers::always(&addresses(&["127.0.0.1", "::1"])));
    let port = server.address.port();
    let hosts = [
        "127.0.0.1",
        "[::1]",
        "[::ffff:127.0.0.1]",
        "[::ffff:7f00:1]",
        "localhost",
        "LOCALHOST",
        "2130706433",
        "0x7f000001",
        "0177.0.0.1",
        "127.1",
        "0",
        "169.254.169.254",
        "[fd00:ec2::254]",
        "[64:ff9b::7f00:1]",
        "[2002:a9fe:a9fe::]",
        "10.0.0.1",
        "192.168.1.1",
    ];
    for host in hosts {
        for scheme in ["http", "https"] {
            let address = format!("{scheme}://{host}:{port}/");
            assert!(refused(&client, &address, Reach::public()).await, "{address}");
        }
    }

    assert_eq!(server.connections(), 0);
}

#[tokio::test]
async fn an_allowed_network_opens_exactly_its_addresses() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let client = client();
    assert!(refused(&client, &server.url("/"), networks(&["127.0.0.2/32", "10.0.0.0/8"])).await);
    assert_eq!(server.connections(), 0);
    get(&client, &server.url("/"), networks(&["10.0.0.0/8", "127.0.0.0/8"])).await.expect("an answer");
    assert_eq!(server.connections(), 1);
}

#[tokio::test]
async fn a_name_that_resolves_to_an_internal_address_is_refused() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let resolver = Answers::always(&[LOOPBACK]);
    let client = client_with(HttpClientOptions::default(), resolver.clone());
    let address = format!("http://hooks.example.test:{}/", server.address.port());
    assert!(refused(&client, &address, Reach::public()).await);
    assert_eq!((server.connections(), resolver.lookups()), (0, 1));
}

#[tokio::test]
async fn the_name_is_resolved_once_and_the_checked_address_is_the_one_connected_to() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let resolver = Answers::in_turn(&[&[LOOPBACK], &addresses(&["169.254.169.254"])]);
    let client = client_with(HttpClientOptions::default(), resolver.clone());
    let address = format!("http://rebind.example.test:{}/", server.address.port());
    get(&client, &address, networks(&["127.0.0.0/8"])).await.expect("an answer");
    assert_eq!((server.call_count(), resolver.lookups()), (1, 1));
}

#[tokio::test]
async fn of_several_answers_only_the_allowed_ones_are_connected_to() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let options = HttpClientOptions { connect_timeout: Duration::from_secs(20), ..Default::default() };
    let resolver = Answers::always(&addresses(&["169.254.169.254", "10.255.255.1", "127.0.0.1"]));
    let client = client_with(options, resolver);
    let address = format!("http://mixed.example.test:{}/", server.address.port());
    let started = std::time::Instant::now();
    get(&client, &address, networks(&["127.0.0.0/8"])).await.expect("an answer");
    assert!(started.elapsed() < options.connect_timeout);
}

#[tokio::test]
async fn a_name_without_addresses_is_refused() {
    let client = client_with(HttpClientOptions::default(), Answers::always(&[]));
    assert!(refused(&client, "http://nowhere.example.test/", Reach::Anywhere).await);
}

#[tokio::test]
async fn a_closed_port_is_a_failed_connection() {
    let server = LoopbackHttp::answering(KEEPS_OPEN).await;
    let address = server.url("/");
    drop(server);
    let error = loop {
        match get(&client(), &address, Reach::Anywhere).await {
            Ok(_) => tokio::task::yield_now().await,
            Err(error) => break error,
        }
    };
    assert!(matches!(error, HttpError::ConnectFailed(_) | HttpError::Broken(_)), "{error}");
}

#[tokio::test]
async fn only_http_and_https_urls_with_a_host_are_called() {
    for address in ["file:///etc/passwd", "gopher://hooks.example.com/", "ws://hooks.example.com/", "mailto:a@b.test"] {
        let outcome = get(&client(), address, Reach::Anywhere).await;
        assert!(matches!(outcome, Err(HttpError::UnsupportedUrl)), "{address}");
    }
}
