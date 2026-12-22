use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::LogLevel;
use eggmail_server::tls::acme::challenge_listener::{ChallengeListener, ChallengeListenerOptions, PATH_PREFIX};
use eggmail_server::tls::acme::error::AcmeErrorKind;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

use crate::renewal_rig::challenges_of;
use crate::stores::{MINUTE, TestStore, only};

const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const TOKEN: &str = "evaGxfADs6pSRb2LAv9IZf17Dt3juxGJ-PCt92wr-oA";
const KEY_AUTHORIZATION: &str =
    "evaGxfADs6pSRb2LAv9IZf17Dt3juxGJ-PCt92wr-oA.9jg46WB3rR_AHD-EBXdN7cBkH1WOu0tA3M9fm21mqTI";
const LONGEST_WAIT: Duration = Duration::from_secs(30);
const PAUSE: Duration = Duration::from_millis(10);

struct Listening {
    port: u16,
    serving: JoinHandle<()>,
}

impl Listening {
    async fn start(store: &TestStore, change: impl FnOnce(&mut ChallengeListenerOptions)) -> Self {
        let challenges = challenges_of(store);
        challenges.publish("default", TOKEN, KEY_AUTHORIZATION).await.expect("published");
        let mut options = ChallengeListenerOptions::new(LOOPBACK, 0);
        change(&mut options);
        let listener = ChallengeListener::new(challenges, Arc::clone(&store.log) as _, options);
        let socket = listener.bind().expect("a free port");
        let port = socket.local_addr().expect("an address").port();
        Self { port, serving: tokio::spawn(listener.serve(socket)) }
    }

    async fn connect(&self) -> TcpStream {
        TcpStream::connect((LOOPBACK, self.port)).await.expect("a connection")
    }

    async fn send(&self, request: &str) -> String {
        send((LOOPBACK, self.port).into(), request).await
    }

    async fn ask_for_the_token(&self) -> String {
        self.send(&request_for("GET", "HTTP/1.1")).await
    }
}

impl Drop for Listening {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

fn request_for(method: &str, version: &str) -> String {
    format!("{method} {PATH_PREFIX}{TOKEN} {version}\r\nHost: mail.example.com\r\n\r\n")
}

async fn send(address: SocketAddr, request: &str) -> String {
    let mut stream = TcpStream::connect(address).await.expect("a connection");
    let _ = stream.write_all(request.as_bytes()).await;
    answer_on(&mut stream).await
}

async fn answer_on(stream: &mut TcpStream) -> String {
    let mut answer = Vec::new();
    let ended = tokio::time::timeout(LONGEST_WAIT, stream.read_to_end(&mut answer)).await;
    let _ = ended.expect("the listener ends the connection");
    String::from_utf8(answer).expect("text")
}

fn parts(answer: &str) -> (String, &str) {
    let (head, body) = answer.split_once("\r\n\r\n").unwrap_or_else(|| panic!("no complete head in '{answer}'"));
    (head.to_ascii_lowercase(), body)
}

on_sqlite_store! {
    async fn a_published_token_is_answered_with_exactly_its_key_authorization(store) {
        let listening = Listening::start(&store, |_| {}).await;
        let answer = listening.ask_for_the_token().await;
        let (head, body) = parts(&answer);
        assert_eq!(body, KEY_AUTHORIZATION);
        assert!(head.starts_with("http/1.1 200 ok\r\n"), "{head}");
        let length = format!("content-length: {}", KEY_AUTHORIZATION.len());
        let content_type = "content-type: application/octet-stream";
        for field in [length.as_str(), content_type, "connection: close", "cache-control: no-store"] {
            assert!(head.lines().any(|line| line == field), "{field} is not in {head}");
        }

        let shown = format!("answered the ACME HTTP-01 challenge for token {}... (127.0.0.1)", &TOKEN[..8]);
        assert!(store.logged().iter().any(|line| line.ends_with(&shown)), "{:?}", store.logged());
        assert!(!store.logged().iter().any(|line| line.contains(KEY_AUTHORIZATION)));
    }

    async fn http_1_0_and_head_requests_are_answered_too(store) {
        let listening = Listening::start(&store, |_| {}).await;
        let old = listening.send(&format!("GET {PATH_PREFIX}{TOKEN} HTTP/1.0\r\n\r\n")).await;
        assert_eq!(parts(&old).1, KEY_AUTHORIZATION);

        let answer = listening.send(&request_for("HEAD", "HTTP/1.1")).await;
        let (head, body) = parts(&answer);
        assert!(head.starts_with("http/1.1 200 ok\r\n"), "{head}");
        assert!(head.contains(&format!("content-length: {}", KEY_AUTHORIZATION.len())), "{head}");
        assert_eq!(body, "");
    }

    async fn everything_but_a_published_token_is_refused_without_a_body(store) {
        let listening = Listening::start(&store, |_| {}).await;
        let known = format!("{PATH_PREFIX}{TOKEN}");
        for (request, status) in [
            ("GET / HTTP/1.1".to_owned(), 404),
            ("GET /index.html HTTP/1.1".to_owned(), 404),
            ("GET /.well-known/acme-challenge/ HTTP/1.1".to_owned(), 404),
            ("GET /.well-known/acme-challenge HTTP/1.1".to_owned(), 404),
            ("GET /.well-known/ HTTP/1.1".to_owned(), 404),
            ("GET /.well-known/security.txt HTTP/1.1".to_owned(), 404),
            ("GET /.well-known/acme-challenge/unknown-token-0123456789 HTTP/1.1".to_owned(), 404),
            (format!("GET {known}?x=1 HTTP/1.1"), 404),
            (format!("GET {known}/ HTTP/1.1"), 404),
            (format!("GET {known}/extra HTTP/1.1"), 404),
            (format!("GET {known}%00 HTTP/1.1"), 404),
            ("GET /.well-known/acme-challenge/../../etc/passwd HTTP/1.1".to_owned(), 404),
            ("GET /.well-known/acme-challenge/%2e%2e%2f%2e%2e%2fetc%2fpasswd HTTP/1.1".to_owned(), 404),
            (format!("GET /{known} HTTP/1.1"), 404),
            (format!("GET /.WELL-KNOWN/ACME-CHALLENGE/{TOKEN} HTTP/1.1"), 404),
            (format!("GET http://mail.example.com{known} HTTP/1.1"), 404),
            ("GET * HTTP/1.1".to_owned(), 404),
            (format!("POST {known} HTTP/1.1\r\nContent-Length: 0"), 405),
            (format!("PUT {known} HTTP/1.1"), 405),
            (format!("DELETE {known} HTTP/1.1"), 405),
            ("OPTIONS * HTTP/1.1".to_owned(), 405),
            ("CONNECT mail.example.com:443 HTTP/1.1".to_owned(), 405),
            (format!("get {known} HTTP/1.1"), 405),
            (format!("GET {known} HTTP/2.0"), 400),
            (format!("GET {known}"), 400),
            ("GET  /x  HTTP/1.1".to_owned(), 400),
            ("\u{16}\u{3}\u{1}\u{2}\u{0}\u{1}\u{0}\u{1}\u{3}\u{3}".to_owned(), 400),
        ] {
            let answer = listening.send(&format!("{request}\r\n\r\n")).await;
            let (head, body) = parts(&answer);
            assert!(head.starts_with(&format!("http/1.1 {status} ")), "{request}: {head}");
            assert!(head.contains("content-length: 0"), "{request}: {head}");
            assert_eq!(body, "", "{request}");
        }
    }

    async fn an_oversized_request_head_gets_no_token(store) {
        let listening = Listening::start(&store, |_| {}).await;
        let padding = "a".repeat(20_000);
        let request = format!("GET {PATH_PREFIX}{TOKEN} HTTP/1.1\r\nX-Padding: {padding}\r\n\r\n");
        let answer = listening.send(&request).await;
        assert!(answer.is_empty() || answer.starts_with("HTTP/1.1 431 "), "{answer}");
    }

    async fn a_request_that_is_not_a_get_learns_what_is_allowed(store) {
        let listening = Listening::start(&store, |_| {}).await;
        let request = format!("POST {PATH_PREFIX}{TOKEN} HTTP/1.1\r\nContent-Length: 5\r\n\r\nhello");
        let answer = listening.send(&request).await;
        let (head, body) = parts(&answer);
        assert!(head.starts_with("http/1.1 405 ") && head.contains("allow: get, head"), "{head}");
        assert_eq!(body, "");
    }

    async fn silent_and_vanishing_clients_do_not_stop_the_listener(store) {
        let listening = Listening::start(&store, |_| {}).await;
        drop(listening.connect().await);
        let mut half = listening.connect().await;
        half.write_all(b"GET /.well-known/acme-chal").await.expect("sent");
        drop(half);
        assert_eq!(parts(&listening.ask_for_the_token().await).1, KEY_AUTHORIZATION);
    }

    async fn one_network_holds_only_its_share_of_connections_and_gets_them_back(store) {
        let listening = Listening::start(&store, |options| {
            options.max_connections_per_network = 2;
            (options.head_timeout, options.request_timeout) = (MINUTE, 2 * MINUTE);
        })
        .await;
        let (first, _second) = (listening.connect().await, listening.connect().await);
        assert_eq!(listening.ask_for_the_token().await, "");

        drop(first);
        while !listening.ask_for_the_token().await.ends_with(KEY_AUTHORIZATION) {
            tokio::time::sleep(PAUSE).await;
        }
    }

    async fn a_request_that_does_not_arrive_in_time_is_dropped_without_an_answer(store) {
        let listening = Listening::start(&store, |options| options.head_timeout = Duration::from_millis(100)).await;
        for beginning in ["", "\r\n\r\n", "GET /.well-known/acme-chal"] {
            assert_eq!(listening.send(beginning).await, "", "{beginning:?}");
        }

        assert_eq!(parts(&listening.ask_for_the_token().await).1, KEY_AUTHORIZATION);
    }

    async fn the_default_address_answers_over_ipv4_and_ipv6(store) {
        let every_address = IpAddr::V6(Ipv6Addr::UNSPECIFIED);
        let listening = Listening::start(&store, |options| options.address = every_address).await;
        assert_eq!(parts(&listening.ask_for_the_token().await).1, KEY_AUTHORIZATION);

        let ipv6 = IpAddr::V6(Ipv6Addr::LOCALHOST);
        if TcpListener::bind((ipv6, 0)).await.is_ok() {
            let answer = send((ipv6, listening.port).into(), &request_for("GET", "HTTP/1.1")).await;
            assert_eq!(parts(&answer).1, KEY_AUTHORIZATION);
        }
    }

    async fn a_long_or_unprintable_path_is_shortened_in_the_log(store) {
        let listening = Listening::start(&store, |_| {}).await;
        listening.send(&format!("GET /{} HTTP/1.1\r\n\r\n", "x".repeat(200))).await;
        let refused = store.log.at(LogLevel::Debug).into_iter().map(|entry| entry.message);
        let refused = only(refused.filter(|message| message.contains("refused a request")).collect());
        assert_eq!(refused, format!("HTTP-01 listener refused a request for /{}...", "x".repeat(79)));
    }

    async fn a_port_in_use_stops_orders_with_advice_and_is_retried_until_it_is_free(store) {
        let occupant = TcpListener::bind((LOOPBACK, 0)).await.expect("a free port");
        let port = occupant.local_addr().expect("an address").port();
        let challenges = challenges_of(&store);
        let mut options = ChallengeListenerOptions::new(LOOPBACK, port);
        options.retry_interval = Duration::from_millis(20);
        let listener = ChallengeListener::new(Arc::clone(&challenges), Arc::clone(&store.log) as _, options);
        let problem = listener.bind().expect_err("the port is taken");
        for part in ["already in use", &format!("port {port}"), "Acme:Http01ListenPort", "DNS-01"] {
            assert!(problem.contains(part), "{part} is not in {problem}");
        }

        let error = challenges.wait_for_listener(MINUTE).await.expect_err("no listener");
        assert_eq!((error.kind, error.message), (AcmeErrorKind::ListenerUnavailable, problem.clone()));

        let running = tokio::spawn(listener.run());
        tokio::time::sleep(Duration::from_millis(100)).await;
        drop(occupant);
        while challenges.wait_for_listener(MINUTE).await.is_err() {
            tokio::time::sleep(PAUSE).await;
        }

        assert_eq!(only(store.log.at(LogLevel::Error)).message, problem);
        assert_eq!(parts(&send((LOOPBACK, port).into(), "GET / HTTP/1.1\r\n\r\n").await).1, "");
        running.abort();
    }

    async fn an_order_waits_for_the_first_bind_but_not_forever(store) {
        let challenges = challenges_of(&store);
        let error = challenges.wait_for_listener(Duration::from_millis(50)).await.expect_err("nothing listens");
        assert_eq!(error.message, "The HTTP-01 listener has not started.");

        let options = ChallengeListenerOptions::new(LOOPBACK, 0);
        let listener = ChallengeListener::new(Arc::clone(&challenges), Arc::clone(&store.log) as _, options);
        let binding = async {
            tokio::time::sleep(PAUSE).await;
            listener.bind().expect("a free port")
        };
        let (waited, _socket) = tokio::join!(challenges.wait_for_listener(MINUTE), binding);
        assert_eq!(waited.err(), None);
    }

    async fn an_address_this_host_does_not_have_is_a_problem_that_names_the_setting(store) {
        let options = ChallengeListenerOptions::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1)), 0);
        let listener = ChallengeListener::new(challenges_of(&store), Arc::clone(&store.log) as _, options);
        let problem = listener.bind().expect_err("not an address of this host");
        assert!(problem.contains("Acme:Http01BindAddress"), "{problem}");
    }
}
