use std::io;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::BoxFuture;
use eggmail_http_client::{
    Bytes, HeaderMap, HostResolver, HttpClient, HttpClientOptions, HttpError, HttpRequest, HttpResponse, Method, Reach,
    Url,
};
use eggmail_testkit::LocalhostTls;

pub(crate) const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
pub(crate) const PATIENCE: Duration = Duration::from_secs(60);
pub(crate) const KEEPS_OPEN: &str = "HTTP/1.1 200 OK\r\nContent-Length: 4\r\n\r\ndone";

pub(crate) struct Answers {
    answers: Mutex<Vec<Vec<IpAddr>>>,
    lookups: AtomicUsize,
}

impl Answers {
    pub(crate) fn always(addresses: &[IpAddr]) -> Arc<Self> {
        Self::in_turn(&[addresses])
    }

    pub(crate) fn in_turn(answers: &[&[IpAddr]]) -> Arc<Self> {
        let answers = answers.iter().rev().map(|addresses| addresses.to_vec()).collect();
        Arc::new(Self { answers: Mutex::new(answers), lookups: AtomicUsize::new(0) })
    }

    pub(crate) fn lookups(&self) -> usize {
        self.lookups.load(Ordering::SeqCst)
    }

    fn next(&self) -> Vec<IpAddr> {
        self.lookups.fetch_add(1, Ordering::SeqCst);
        let mut answers = self.answers.lock().unwrap_or_else(PoisonError::into_inner);
        if answers.len() > 1 { answers.pop() } else { answers.last().cloned() }.unwrap_or_default()
    }
}

impl HostResolver for Answers {
    fn resolve<'a>(&'a self, _host: &'a str) -> BoxFuture<'a, io::Result<Vec<IpAddr>>> {
        Box::pin(async move { Ok(self.next()) })
    }
}

pub(crate) fn client() -> HttpClient {
    client_with(HttpClientOptions::default(), Answers::always(&[LOOPBACK]))
}

pub(crate) fn client_with(options: HttpClientOptions, resolver: Arc<Answers>) -> HttpClient {
    let roots = LocalhostTls::shared().trusted_roots();
    HttpClient::start_with_resolver(roots, options, resolver).expect("supported protocol versions")
}

pub(crate) fn networks(names: &[&str]) -> Reach {
    Reach::public_and(names.iter().map(|name| name.parse().expect("a network")).collect())
}

pub(crate) fn url(text: &str) -> Url {
    Url::parse(text).expect("a URL")
}

pub(crate) async fn get(client: &HttpClient, address: &str, reach: Reach) -> Result<HttpResponse, HttpError> {
    let url = url(address);
    let request =
        HttpRequest { method: Method::GET, url: &url, headers: HeaderMap::new(), body: Bytes::new(), reach };
    tokio::time::timeout(PATIENCE, client.send(request)).await.expect("an answer in time")
}

pub(crate) async fn text_from(client: &HttpClient, address: &str) -> String {
    let response = get(client, address, Reach::Anywhere).await.expect("an answer");
    let content = response.body.read(1024).await.expect("a body");
    assert!(content.is_complete);
    String::from_utf8(content.bytes).expect("text")
}
