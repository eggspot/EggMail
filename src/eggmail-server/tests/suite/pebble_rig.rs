use std::env;
use std::io::{Read as _, Write as _};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eggmail_core::{Jitter, NullLog, ids};
use eggmail_http_client::{
    HeaderMap, HeaderValue, HttpClient, HttpClientOptions, HttpRequest, Method, Reach, Url, header,
};
use eggmail_server::settings::tls::AcmeSettings;
use eggmail_server::tls::acme::authority::{AuthorityTiming, CertificateAuthority};
use eggmail_server::tls::acme::challenge_listener::{ChallengeListener, ChallengeListenerOptions};
use eggmail_server::tls::acme::http_challenges::HttpChallenges;
use eggmail_server::tls::acme::renewal::{CertificateRenewal, CertificateRenewalParts, FAILED, ISSUED};
use eggmail_server::tls::material::{CertificateMaterial, certificates_in};
use eggmail_server::trusted_roots;
use eggmail_storage::records::{AcmeAccount, AcmeRenewal, StoredCertificate};
use eggmail_testkit::{PlainSecrets, external_service};
use eggmail_tls::Certificate;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use serde_json::{Value, json};
use time::OffsetDateTime;
use tokio::sync::{Mutex, MutexGuard};
use tokio::task::JoinHandle;
use tokio::time::{sleep, timeout};

use crate::acme_rig::owned;
use crate::fake_cloudflare::{FakeCloudflare, RecordChange};
use crate::renewal_rig::{challenges_of, settings};
use crate::stores::{TestStore, only};

const ZONE: &str = "acme-test.example";
const LOOPBACK: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);
const DEFAULT_HTTP_PORT: u16 = 5002;
const LONGEST_WAIT_FOR_THE_PORT: Duration = Duration::from_secs(10);
const BETWEEN_LOOKS_AT_THE_PORT: Duration = Duration::from_millis(20);
const MANAGEMENT_PORT_OFFSET: u16 = 1000;
const DEFAULT_DNS_SERVER: &str = "http://localhost:8055";
const LONGEST_ORDER: Duration = Duration::from_secs(120);
const LARGEST_ANSWER: usize = 1024 * 1024;
const TIMING: AuthorityTiming =
    AuthorityTiming { first_poll: Duration::from_millis(50), request_timeout: Duration::from_secs(30) };
const SERIAL_AFTER_THE_VERSION: [u8; 6] = [0xA0, 0x03, 0x02, 0x01, 0x02, 0x02];

static HTTP_PORT_IN_USE: Mutex<()> = Mutex::const_new(());

pub(crate) struct Pebble {
    pub(crate) directory_url: String,
    pub(crate) http: HttpClient,
}

impl Pebble {
    pub(crate) fn find() -> Option<Self> {
        external_service("EGGMAIL_TEST_ACME_DIRECTORY").map(Self::at)
    }

    pub(crate) fn requiring_external_accounts() -> Option<Self> {
        external_service("EGGMAIL_TEST_ACME_EAB_DIRECTORY").map(Self::at)
    }

    fn at(directory_url: String) -> Self {
        let http = HttpClient::start(web_roots(), HttpClientOptions::default()).expect("the client starts");
        Self { directory_url, http }
    }

    pub(crate) async fn root(&self) -> CertificateDer<'static> {
        let pem = self.manage(Method::GET, "/roots/0", String::new()).await;
        only(certificates_in(&pem).expect("the root certificate is readable"))
    }

    pub(crate) async fn advise(&self, certificate: &StoredCertificate, answer: &str) {
        let advice = json!({ "Certificate": certificate.chain_pem, "ARIResponse": answer });
        self.manage(Method::POST, "/set-renewal-info/", advice.to_string()).await;
    }

    async fn manage(&self, method: Method, path: &str, body: String) -> String {
        let url = self.management_url().join(path).expect("a path of the management server");
        let content_type = HeaderValue::from_static("application/json");
        let client_name = HeaderValue::from_static("EggMail-Tests/1.0");
        let headers = HeaderMap::from_iter([(header::CONTENT_TYPE, content_type), (header::USER_AGENT, client_name)]);
        let request = HttpRequest { method, url: &url, headers, body: body.into(), reach: Reach::Anywhere };
        let response = self.http.send(request).await.unwrap_or_else(|error| panic!("{url} answers: {error}"));
        assert!(response.status.is_success(), "{url}: {}", response.status);
        let content = response.body.read(LARGEST_ANSWER).await.expect("the answer is readable");
        String::from_utf8(content.bytes).expect("text")
    }

    fn management_url(&self) -> Url {
        let mut url = Url::parse(&self.directory_url).expect("the directory is a URL");
        let port = url.port().expect("the directory names its port") + MANAGEMENT_PORT_OFFSET;
        url.set_port(Some(port)).expect("a URL with a host");
        url
    }
}

pub(crate) fn web_roots() -> RootCertStore {
    let Ok(file) = env::var("EGGMAIL_TEST_ACME_CA_FILE") else {
        return (*trusted_roots::load(&NullLog)).clone();
    };
    let pem = std::fs::read_to_string(file).expect("EGGMAIL_TEST_ACME_CA_FILE is readable");
    let mut roots = RootCertStore::empty();
    for authority in certificates_in(&pem).expect("PEM certificates") {
        roots.add(authority).expect("an authority certificate");
    }

    roots
}

pub(crate) fn http_port() -> u16 {
    let chosen = env::var("EGGMAIL_TEST_ACME_HTTP_PORT").ok();
    chosen.map_or(DEFAULT_HTTP_PORT, |port| port.parse().expect("EGGMAIL_TEST_ACME_HTTP_PORT is a port"))
}

pub(crate) async fn own_the_http_port() -> MutexGuard<'static, ()> {
    let turn = HTTP_PORT_IN_USE.lock().await;
    let deadline = Instant::now() + LONGEST_WAIT_FOR_THE_PORT;
    while TcpListener::bind((LOOPBACK, http_port())).is_err() {
        assert!(Instant::now() < deadline, "the test before this one gives the port for HTTP-01 back");
        sleep(BETWEEN_LOOKS_AT_THE_PORT).await;
    }

    turn
}

pub(crate) fn new_host(label: &str) -> String {
    format!("{label}-{}.{ZONE}", &ids::compact(ids::new_id())[20..])
}

fn tell_the_dns_server(path: &str, record: &Value) {
    let server = env::var("EGGMAIL_TEST_ACME_CHALLTESTSRV").unwrap_or_else(|_| DEFAULT_DNS_SERVER.to_owned());
    let address = server.trim_start_matches("http://").trim_end_matches('/');
    let body = record.to_string();
    let mut stream = TcpStream::connect(address).unwrap_or_else(|error| panic!("{address} answers: {error}"));
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {address}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).expect("the DNS server reads");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("an answer");
    assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
}

pub(crate) async fn working_dns() -> FakeCloudflare {
    let cloudflare = broken_dns().await;
    cloudflare.tell_of_changes(|change| match change {
        RecordChange::Created { name, content } => {
            tell_the_dns_server("/set-txt", &json!({ "host": format!("{name}."), "value": content }));
        }
        RecordChange::Deleted { name } => {
            tell_the_dns_server("/clear-txt", &json!({ "host": format!("{name}.") }));
        }
    });
    cloudflare
}

pub(crate) async fn broken_dns() -> FakeCloudflare {
    FakeCloudflare::with_zone(ZONE).await
}

pub(crate) struct ServedChallenges {
    serving: JoinHandle<()>,
}

impl Drop for ServedChallenges {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

pub(crate) struct PebbleRig<'a> {
    pub(crate) pebble: Pebble,
    pub(crate) store: &'a TestStore,
}

impl<'a> PebbleRig<'a> {
    pub(crate) fn new(pebble: Pebble, store: &'a TestStore) -> Self {
        store.clock.set_wall_clock(OffsetDateTime::now_utc());
        Self { pebble, store }
    }

    pub(crate) fn authority(&self) -> CertificateAuthority {
        let (clock, log) = (self.store.clock.clone(), self.store.log.clone());
        CertificateAuthority::new(self.pebble.http.clone(), self.pebble.directory_url.clone(), TIMING, clock, log)
    }

    pub(crate) fn settings_for(&self, names: &[&str], values: &[(&str, &str)]) -> AcmeSettings {
        AcmeSettings { domains: owned(names), ..settings(values) }
    }

    pub(crate) fn over_dns(&self, cloudflare: &FakeCloudflare, settings: AcmeSettings) -> CertificateRenewal {
        CertificateRenewal::new(CertificateRenewalParts {
            dns: Some(cloudflare.records()),
            ..self.parts(settings, None)
        })
    }

    pub(crate) fn over_http(&self, challenges: &Arc<HttpChallenges>, settings: AcmeSettings) -> CertificateRenewal {
        CertificateRenewal::new(self.parts(settings, Some(Arc::clone(challenges))))
    }

    fn parts(&self, settings: AcmeSettings, http: Option<Arc<HttpChallenges>>) -> CertificateRenewalParts {
        CertificateRenewalParts {
            config: self.store.config.clone(),
            secrets: Arc::new(PlainSecrets),
            authority: self.authority(),
            dns: None,
            http,
            settings,
            clock: self.store.clock.clone(),
            log: self.store.log.clone(),
            jitter: Jitter::fixed(0.0),
        }
    }

    pub(crate) fn listen_on(&self, port: u16) -> (Arc<HttpChallenges>, ServedChallenges) {
        let challenges = challenges_of(self.store);
        let options = ChallengeListenerOptions::new(LOOPBACK, port);
        let listener = ChallengeListener::new(Arc::clone(&challenges), self.store.log.clone(), options);
        let socket = listener.bind().expect("the port for HTTP-01 is free");
        (challenges, ServedChallenges { serving: tokio::spawn(listener.serve(socket)) })
    }

    pub(crate) async fn check(&self, renewal: &CertificateRenewal) -> bool {
        let checked = timeout(LONGEST_ORDER, renewal.check_once()).await.expect("the CA answers in time");
        checked.expect("the check runs")
    }

    pub(crate) async fn issue(&self, renewal: &CertificateRenewal) -> StoredCertificate {
        assert!(self.check(renewal).await, "{:#?}", self.store.logged());
        assert_eq!(self.state().await.status, ISSUED);
        let certificate = self.certificate().await;
        self.is_trusted(&certificate).await;
        certificate
    }

    pub(crate) async fn fail(&self, renewal: &CertificateRenewal) -> String {
        assert!(!self.check(renewal).await);
        let state = self.state().await;
        assert_eq!(state.status, FAILED);
        state.last_error.expect("the reason is stored")
    }

    pub(crate) async fn certificates(&self) -> Vec<StoredCertificate> {
        self.store.config.certificates().await.expect("the certificates are readable")
    }

    pub(crate) async fn certificate(&self) -> StoredCertificate {
        only(self.certificates().await)
    }

    pub(crate) async fn state(&self) -> AcmeRenewal {
        only(self.store.config.acme_renewals().await.expect("the renewals are readable"))
    }

    pub(crate) async fn account(&self) -> Option<AcmeAccount> {
        self.store.config.acme_account(&self.pebble.directory_url).await.expect("the accounts are readable")
    }

    pub(crate) fn count_logged(&self, part: &str) -> usize {
        self.store.logged().iter().filter(|line| line.contains(part)).count()
    }

    pub(crate) fn orders(&self) -> usize {
        self.count_logged("ordering certificate '")
    }

    pub(crate) async fn is_trusted(&self, certificate: &StoredCertificate) {
        let material = CertificateMaterial::of_stored(certificate, &PlainSecrets).expect("the certificate is readable");
        material.certified_key().expect("the key belongs to the certificate");
        let parse = |encoded: &CertificateDer<'_>| Certificate::parse(encoded).expect("a certificate");
        let chain = certificates_in(&certificate.chain_pem).expect("the chain is readable");
        let [leaf, intermediate] = &chain.iter().map(parse).collect::<Vec<_>>()[..] else {
            panic!("the chain has {} certificates", chain.len());
        };
        let root = parse(&self.pebble.root().await);
        assert!(leaf.is_signed_by(intermediate.public_key_info()), "{}", leaf.issuer());
        assert!(intermediate.is_signed_by(root.public_key_info()), "{}", intermediate.issuer());
    }
}

pub(crate) fn has_a_serial_pebble_cannot_find(certificate: &StoredCertificate) -> bool {
    let chain = certificates_in(&certificate.chain_pem).expect("the chain is readable");
    let leaf = chain.first().expect("a certificate");
    let start = memchr::memmem::find(leaf, &SERIAL_AFTER_THE_VERSION).expect("a version 3 certificate");
    leaf[start + SERIAL_AFTER_THE_VERSION.len() + 1] == 0
}
