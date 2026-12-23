use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::Body;
use axum::routing::{get, post};
use axum::{Extension, Router};
use bytes::Bytes;
use eggmail_core::IpNetwork;
use eggmail_core::log::NullLog;
use eggmail_server::api::call::ClientConnection;
use eggmail_server::web::server::{WebLimits, WebServer, WebServerOptions, WebStartError};
use eggmail_server::web::trusted_proxies::TrustedProxies;
use eggmail_testkit::LocalhostTls;
use http::{Request, StatusCode};
use http_body_util::{BodyExt as _, Empty};
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::SupportedProtocolVersion;
use rustls::pki_types::ServerName;
use rustls::version::{TLS12, TLS13};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;
use tokio::sync::Notify;
use tokio_rustls::TlsConnector;
use tokio_rustls::client::TlsStream;

use crate::action_rig::eventually;
use crate::api_rig::ApiRig;
use crate::web_site::{NOT_FOR_VISITORS, Pages, site_of};

const LOOPBACK: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
const LONGEST_WAIT: Duration = Duration::from_secs(30);
const WELL_BEFORE: Duration = Duration::from_secs(15);
const SHORT: Duration = Duration::from_millis(200);
const ASK_AND_CLOSE: &str = "GET /client HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n";
const ASK: &str = "GET /client HTTP/1.1\r\nHost: localhost\r\n\r\n";
const LARGE_ANSWER: usize = 64 * 1024 * 1024;

fn start(site: Router, limits: WebLimits) -> WebServer {
    start_behind(&[], site, limits)
}

fn start_behind(proxies: &[&str], site: Router, limits: WebLimits) -> WebServer {
    let networks = proxies.iter().map(|network| network.parse::<IpNetwork>().expect("a network")).collect();
    let options = WebServerOptions {
        http: LOOPBACK,
        https: Some(LOOPBACK),
        admin_keys: Some(LOOPBACK),
        trusted_proxies: TrustedProxies::new(networks),
        limits,
    };
    let certificates = LocalhostTls::shared().server_certificates();
    WebServer::start(&options, site, certificates, Arc::new(NullLog)).expect("the server starts")
}

async fn describe(Extension(client): Extension<ClientConnection>) -> String {
    let encryption = if client.is_encrypted { "encrypted" } else { "plain" };
    format!("{} {encryption}{}", client.address, if client.is_on_admin_key_port { " for admin keys" } else { "" })
}

async fn receive(body: Bytes) -> String {
    format!("{} bytes", body.len())
}

fn small_site() -> Router {
    Router::new()
        .route("/client", get(describe))
        .route("/upload", post(receive))
        .route("/large", get(async || Body::from(vec![b'x'; LARGE_ANSWER])))
}

fn site_waiting_for(finish: &Arc<Notify>) -> Router {
    let finish = Arc::clone(finish);
    let wait = move || {
        let finish = Arc::clone(&finish);
        async move {
            finish.notified().await;
            "finished"
        }
    };
    Router::new().route("/slow", get(wait))
}

async fn connect_and_send(address: SocketAddr, request: &str) -> TcpStream {
    let mut stream = TcpStream::connect(address).await.expect("a connection");
    stream.write_all(request.as_bytes()).await.expect("the request is sent");
    stream
}

async fn read_all(stream: &mut (impl AsyncRead + Unpin)) -> String {
    let mut answer = Vec::new();
    let ended = tokio::time::timeout(LONGEST_WAIT, stream.read_to_end(&mut answer)).await;
    let _ = ended.expect("the server ends the connection");
    String::from_utf8_lossy(&answer).into_owned()
}

async fn ask(address: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(address).await.expect("a connection");
    let _ = stream.write_all(request.as_bytes()).await;
    read_all(&mut stream).await
}

async fn encrypted(
    server: &WebServer,
    version: &'static SupportedProtocolVersion,
    protocol: &[u8],
) -> TlsStream<TcpStream> {
    let mut config = (*LocalhostTls::shared().client_config(&[version])).clone();
    config.alpn_protocols = vec![protocol.to_vec()];
    let address = server.https_address().expect("an encrypted entrance");
    let stream = TcpStream::connect(address).await.expect("a connection");
    let name = ServerName::try_from("localhost").expect("a host name");
    TlsConnector::from(Arc::new(config)).connect(name, stream).await.expect("an encrypted connection")
}

#[tokio::test]
async fn both_entrances_say_who_the_client_is() {
    let server = start(small_site(), WebLimits::default());
    let request = ASK_AND_CLOSE.replace("\r\n\r\n", "\r\nX-Forwarded-For: 203.0.113.9\r\n\r\n");
    let answer = ask(server.http_address(), &request).await;
    assert!(answer.starts_with("HTTP/1.1 200 OK\r\n"), "{answer}");
    assert!(answer.ends_with("\r\n\r\n127.0.0.1 plain"), "{answer}");

    for version in [&TLS12, &TLS13] {
        let mut stream = encrypted(&server, version, b"http/1.1").await;
        stream.write_all(request.as_bytes()).await.expect("the request is sent");
        let answer = read_all(&mut stream).await;
        assert!(answer.ends_with("\r\n\r\n127.0.0.1 encrypted"), "{answer}");
    }
}

#[tokio::test]
async fn a_trusted_proxy_names_the_client() {
    let server = start_behind(&["127.0.0.0/8", "10.42.0.0/16"], small_site(), WebLimits::default());
    for (headers, client) in [
        ("X-Forwarded-For: 203.0.113.9\r\nX-Forwarded-Proto: https", "203.0.113.9 encrypted"),
        ("X-Forwarded-For: 203.0.113.9\r\nX-Forwarded-Proto: http", "203.0.113.9 plain"),
        ("X-Forwarded-For: 203.0.113.9", "203.0.113.9 plain"),
        ("X-Forwarded-For: 198.51.100.1, 203.0.113.9", "203.0.113.9 plain"),
        ("X-Forwarded-For: 198.51.100.1\r\nX-Forwarded-For: 203.0.113.9", "203.0.113.9 plain"),
        ("X-Forwarded-For: 198.51.100.1, 203.0.113.9, 10.42.0.7", "203.0.113.9 plain"),
        ("X-Forwarded-For: 10.42.0.8, 10.42.0.7", "10.42.0.8 plain"),
        ("X-Forwarded-For: 198.51.100.1, somebody", "127.0.0.1 plain"),
        ("X-Forwarded-For: 198.51.100.1, somebody, 10.42.0.7", "10.42.0.7 plain"),
        ("X-Forwarded-For:", "127.0.0.1 plain"),
        ("X-Forwarded-For: 203.0.113.9:51234", "203.0.113.9 plain"),
        ("X-Forwarded-For: 2001:db8::9", "2001:db8::9 plain"),
        ("X-Forwarded-For: [2001:db8::9]:51234", "2001:db8::9 plain"),
        ("X-Forwarded-For: ::ffff:203.0.113.9", "203.0.113.9 plain"),
        ("X-Forwarded-Proto: http, https", "127.0.0.1 encrypted"),
        ("Forwarded: for=203.0.113.9;proto=https", "127.0.0.1 plain"),
    ] {
        let request = ASK_AND_CLOSE.replace("\r\n\r\n", &format!("\r\n{headers}\r\n\r\n"));
        let answer = ask(server.http_address(), &request).await;
        assert!(answer.ends_with(&format!("\r\n\r\n{client}")), "{headers}: {answer}");
        let answer = ask(server.admin_key_address().expect("an entrance for admin keys"), &request).await;
        assert!(answer.ends_with("\r\n\r\n127.0.0.1 plain for admin keys"), "{headers}: {answer}");
    }
}

#[tokio::test]
async fn the_entrance_for_admin_keys_says_what_it_is() {
    let server = start(small_site(), WebLimits::default());
    let entrance = server.admin_key_address().expect("an entrance for admin keys");
    assert!(ask(entrance, ASK_AND_CLOSE).await.ends_with("\r\n\r\n127.0.0.1 plain for admin keys"));
    assert!(ask(server.http_address(), ASK_AND_CLOSE).await.ends_with("\r\n\r\n127.0.0.1 plain"));
}

#[tokio::test]
async fn one_connection_carries_several_requests_at_once_with_http_2() {
    let server = start(small_site(), WebLimits::default());
    let stream = encrypted(&server, &TLS13, b"h2").await;
    assert_eq!(stream.get_ref().1.alpn_protocol(), Some(&b"h2"[..]));
    let handshake = hyper::client::conn::http2::handshake(TokioExecutor::new(), TokioIo::new(stream)).await;
    let (sender, conversation) = handshake.expect("the server speaks HTTP/2");
    tokio::spawn(conversation);
    let ask = async || {
        let request = Request::get("https://localhost/client").body(Empty::<Bytes>::new()).expect("a request");
        let answer = sender.clone().send_request(request).await.expect("an answer");
        assert_eq!(answer.status(), StatusCode::OK);
        answer.into_body().collect().await.expect("the answer is readable").to_bytes()
    };
    let answers: [Bytes; 3] = tokio::join!(ask(), ask(), ask()).into();
    assert_eq!(answers, ["127.0.0.1 encrypted"; 3]);
}

#[tokio::test]
async fn a_client_that_stays_silent_is_let_go() {
    let limits = WebLimits { idle_timeout: SHORT, handshake_timeout: SHORT, ..WebLimits::default() };
    let server = start(small_site(), limits);
    let started = Instant::now();
    let answer = ask(server.http_address(), "GET /client HTTP/1.1\r\nHost: local").await;
    assert!(!answer.contains("200 OK"), "{answer}");
    let kept_open = ask(server.http_address(), ASK).await;
    assert!(kept_open.contains("200 OK"), "{kept_open}");
    assert_eq!(ask(server.https_address().expect("an encrypted entrance"), "").await, "");
    assert!(started.elapsed() < WELL_BEFORE, "{:?}", started.elapsed());
}

#[tokio::test]
async fn an_upload_that_stops_half_way_is_ended() {
    let server = start(small_site(), WebLimits { longest_pause: SHORT, ..WebLimits::default() });
    let whole = "POST /upload HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\nContent-Length: 5\r\n\r\nhello";
    let answer = ask(server.http_address(), whole).await;
    assert!(answer.ends_with("\r\n\r\n5 bytes"), "{answer}");

    let started = Instant::now();
    let answer = ask(server.http_address(), &whole.replace("Length: 5", "Length: 500")).await;
    assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
    assert!(started.elapsed() < WELL_BEFORE, "{:?}", started.elapsed());
}

#[tokio::test]
async fn a_client_that_stops_reading_gives_its_place_back() {
    let limits = WebLimits { max_connections: 1, longest_pause: SHORT, ..WebLimits::default() };
    let server = start(small_site(), limits);
    let address = server.http_address();
    let _stalled = connect_and_send(address, &ASK.replace("/client", "/large")).await;
    eventually("the place is free again", async || ask(address, ASK_AND_CLOSE).await.contains("200 OK")).await;
}

#[tokio::test]
async fn a_full_server_accepts_nobody_else() {
    let server = start(small_site(), WebLimits { max_connections: 1, ..WebLimits::default() });
    let address = server.http_address();
    let mut first = connect_and_send(address, ASK).await;
    let mut start_of_answer = [0; 15];
    first.read_exact(&mut start_of_answer).await.expect("an answer");
    assert_eq!(&start_of_answer, b"HTTP/1.1 200 OK");
    assert_eq!(ask(address, ASK_AND_CLOSE).await, "");
    drop(first);
    eventually("the place is free again", async || ask(address, ASK_AND_CLOSE).await.contains("200 OK")).await;
}

#[tokio::test]
async fn a_head_that_is_too_large_is_refused() {
    let server = start(small_site(), WebLimits::default());
    let request = ASK_AND_CLOSE.replace("\r\n\r\n", &format!("\r\nX-Filler: {}\r\n\r\n", "x".repeat(64 * 1024)));
    let answer = ask(server.http_address(), &request).await;
    assert!(answer.is_empty() || answer.starts_with("HTTP/1.1 431 "), "{answer}");
}

#[tokio::test]
async fn a_running_request_finishes_when_the_server_stops() {
    let finish = Arc::new(Notify::new());
    let server = start(site_waiting_for(&finish), WebLimits::default());
    let address = server.http_address();
    let mut stream = connect_and_send(address, &ASK.replace("/client", "/slow")).await;
    tokio::time::sleep(SHORT).await;
    let stopping = tokio::spawn(server.stop(LONGEST_WAIT));
    eventually("nobody else is accepted", async || TcpStream::connect(address).await.is_err()).await;
    assert!(!stopping.is_finished());
    finish.notify_one();
    let answer = read_all(&mut stream).await;
    assert!(answer.ends_with("finished"), "{answer}");
    stopping.await.expect("the server stops");
}

#[tokio::test]
async fn stopping_waits_neither_for_an_idle_client_nor_beyond_its_time() {
    let server = start(small_site(), WebLimits::default());
    let mut idle = connect_and_send(server.http_address(), ASK).await;
    tokio::time::sleep(SHORT).await;
    let started = Instant::now();
    server.stop(LONGEST_WAIT).await;
    assert!(read_all(&mut idle).await.contains("200 OK"));

    let server = start(site_waiting_for(&Arc::default()), WebLimits::default());
    let mut endless = connect_and_send(server.http_address(), &ASK.replace("/client", "/slow")).await;
    tokio::time::sleep(SHORT).await;
    server.stop(SHORT).await;
    assert_eq!(read_all(&mut endless).await, "");
    assert!(started.elapsed() < WELL_BEFORE, "{:?}", started.elapsed());
}

#[tokio::test]
async fn a_port_in_use_is_named() {
    let server = start(small_site(), WebLimits::default());
    let options = WebServerOptions {
        http: server.http_address(),
        https: None,
        admin_keys: None,
        trusted_proxies: TrustedProxies::default(),
        limits: WebLimits::default(),
    };
    let certificates = LocalhostTls::shared().server_certificates();
    let error = WebServer::start(&options, small_site(), certificates, Arc::new(NullLog)).err();
    assert!(matches!(error, Some(WebStartError::Listen { address, .. }) if address == server.http_address()));
}

on_sqlite_store! {
    async fn no_path_leads_out_of_the_pages(store) {
        let rig = ApiRig::new(store).await;
        let pages = Pages::new();
        let server = start(site_of(&rig, pages.files), WebLimits::default());
        let long = format!("/{:.<300}secret.txt", "../");
        for path in [
            "/../secret.txt",
            "/assets/../../secret.txt",
            "/..%2fsecret.txt",
            "/%2e%2e/secret.txt",
            "/%2e%2e%2fsecret.txt",
            "/assets/..%2f..%2fsecret.txt",
            "/%252e%252e/secret.txt",
            "/..\\secret.txt",
            "/assets/..\\..\\secret.txt",
            "/assets/..%5c..%5csecret.txt",
            "/%c0%ae%c0%ae/secret.txt",
            "/%00/../secret.txt",
            "/secret.txt",
            "//secret.txt",
            "/./../secret.txt",
            "/assets/./../../secret.txt",
            "/wwwroot/../secret.txt",
            "/..;/secret.txt",
            "/assets/%2e%2e/%2e%2e/secret.txt",
            "/..%c0%afsecret.txt",
            "/%2e%2e%5csecret.txt",
            "/assets/....//....//secret.txt",
            "file:///secret.txt",
            &long,
        ] {
            let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
            let answer = ask(server.http_address(), &request).await;
            assert!(!answer.contains(NOT_FOR_VISITORS), "{path}: {answer}");
            let status = answer.split(' ').nth(1);
            assert!(matches!(status, Some("200" | "400" | "404")), "{path}: {answer}");
        }
    }
}
