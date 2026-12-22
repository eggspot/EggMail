use std::convert::Infallible;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::connection_limits::{ConnectionLimits, ConnectionPermit};
use eggmail_core::listening::listen;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_http_client::{Bytes, HeaderValue, Method, StatusCode, header};
use http::{Request, Response};
use http_body_util::Full;
use hyper::body::Incoming;
use hyper::server::conn::http1;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{Instant, sleep, timeout};

use super::LOG_SOURCE;
use super::http_challenges::{HttpChallenges, is_plausible_token};

pub const PATH_PREFIX: &str = "/.well-known/acme-challenge/";

const MAX_HEAD_BYTES: usize = 8 * 1024;
const BETWEEN_WARNINGS: Duration = Duration::from_mins(1);
const PAUSE_AFTER_FAILED_ACCEPT: Duration = Duration::from_millis(200);
const SHOWN_TOKEN_LENGTH: usize = 8;
const MAX_SHOWN_PATH: usize = 80;

#[derive(Debug, Clone)]
pub struct ChallengeListenerOptions {
    pub address: IpAddr,
    pub port: u16,
    pub retry_interval: Duration,
    pub max_connections: usize,
    pub max_connections_per_network: usize,
    pub head_timeout: Duration,
    pub request_timeout: Duration,
}

impl ChallengeListenerOptions {
    pub fn new(address: IpAddr, port: u16) -> Self {
        Self {
            address,
            port,
            retry_interval: Duration::from_mins(1),
            max_connections: 128,
            max_connections_per_network: 8,
            head_timeout: Duration::from_secs(2),
            request_timeout: Duration::from_secs(5),
        }
    }
}

pub struct ChallengeListener {
    challenges: Arc<HttpChallenges>,
    log: Arc<dyn MtaLog>,
    options: ChallengeListenerOptions,
}

impl ChallengeListener {
    pub fn new(challenges: Arc<HttpChallenges>, log: Arc<dyn MtaLog>, options: ChallengeListenerOptions) -> Arc<Self> {
        Arc::new(Self { challenges, log, options })
    }

    pub fn bind(&self) -> Result<TcpListener, String> {
        let address = SocketAddr::new(self.options.address, self.options.port);
        let bound = listen(address).and_then(|listener| Ok((listener.local_addr()?, listener)));
        match bound {
            Ok((address, listener)) => {
                self.challenges.listener_started();
                let message = format!("answering ACME HTTP-01 challenges on {address} (GET {PATH_PREFIX}<token> only)");
                self.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
                Ok(listener)
            }
            Err(error) => {
                let problem = self.describe(&error);
                self.challenges.listener_failed(&problem);
                Err(problem)
            }
        }
    }

    fn describe(&self, error: &io::Error) -> String {
        let place = format!("{} port {}", self.options.address, self.options.port);
        match error.kind() {
            io::ErrorKind::AddrInUse => format!(
                "ACME HTTP-01: {place} is already in use (a web server or proxy on this host?). Stop what uses it, or \
                 set Acme:Http01ListenPort to a free port and forward port 80 to that port, or use DNS-01 \
                 (Acme:CloudflareApiToken)."
            ),
            io::ErrorKind::PermissionDenied => format!(
                "ACME HTTP-01: this process is not allowed to listen on {place}. Ports below 1024 need root or the \
                 capability CAP_NET_BIND_SERVICE; in a container set the sysctl net.ipv4.ip_unprivileged_port_start=0 \
                 or set Acme:Http01ListenPort to a high port (for example 8081) and publish it as port 80 (docker run \
                 -p 80:8081), or use DNS-01 (Acme:CloudflareApiToken)."
            ),
            _ => format!(
                "ACME HTTP-01: cannot listen on {place}: {error}. Set Acme:Http01BindAddress / Acme:Http01ListenPort \
                 to something this host can bind, or use DNS-01 (Acme:CloudflareApiToken)."
            ),
        }
    }

    pub async fn run(self: Arc<Self>) {
        let mut last_problem = String::new();
        loop {
            match self.bind() {
                Ok(listener) => return self.serve(listener).await,
                Err(problem) if problem != last_problem => {
                    self.log.write(LogLevel::Error, LOG_SOURCE, &problem, None);
                    last_problem = problem;
                }
                Err(_) => {}
            }

            sleep(self.options.retry_interval).await;
        }
    }

    pub async fn serve(self: Arc<Self>, listener: TcpListener) {
        let limits = ConnectionLimits::new(self.options.max_connections, self.options.max_connections_per_network);
        let mut last_warning: Option<Instant> = None;
        let mut conversations = JoinSet::new();
        loop {
            tokio::select! {
                accepted = listener.accept() => match accepted {
                    Ok((stream, client)) => {
                        if let Some(permit) = limits.admit(client.ip()) {
                            conversations.spawn(Arc::clone(&self).answer(stream, client.ip(), permit));
                        }
                    }
                    Err(error) => {
                        if last_warning.is_none_or(|warned| warned.elapsed() >= BETWEEN_WARNINGS) {
                            last_warning = Some(Instant::now());
                            let message = "the ACME HTTP-01 listener could not accept a connection; continuing \
                                           (logged once a minute)";
                            self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
                        }

                        sleep(PAUSE_AFTER_FAILED_ACCEPT).await;
                    }
                },
                Some(_) = conversations.join_next() => {}
            }
        }
    }

    async fn answer(self: Arc<Self>, stream: TcpStream, client: IpAddr, _permit: ConnectionPermit) {
        let respond = service_fn(|request| self.respond(request, client));
        let conversation = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(self.options.head_timeout)
            .max_buf_size(MAX_HEAD_BYTES)
            .keep_alive(false)
            .serve_connection(TokioIo::new(stream), respond);
        let outcome = timeout(self.options.request_timeout, conversation).await;
        if let Ok(Err(error)) = outcome {
            self.log.write(LogLevel::Debug, LOG_SOURCE, "HTTP-01 listener: a client broke off", Some(&error));
        }
    }

    async fn respond(
        &self,
        request: Request<Incoming>,
        client: IpAddr,
    ) -> Result<Response<Full<Bytes>>, Infallible> {
        if !matches!(*request.method(), Method::GET | Method::HEAD) {
            let mut refusal = response(StatusCode::METHOD_NOT_ALLOWED, "");
            refusal.headers_mut().insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
            return Ok(refusal);
        }

        let path = request.uri().path();
        let is_plain = request.uri().query().is_none() && request.uri().authority().is_none();
        let token = path.strip_prefix(PATH_PREFIX).filter(|token| is_plain && is_plausible_token(token));
        let Some(token) = token else {
            self.debug(|| format!("HTTP-01 listener refused a request for {}", shown(path)));
            return Ok(response(StatusCode::NOT_FOUND, ""));
        };
        let shown_token = &token[..SHOWN_TOKEN_LENGTH];
        let Some(key_authorization) = self.challenges.find(token).await else {
            self.debug(|| format!("HTTP-01 listener: no order waits for token {shown_token}..."));
            return Ok(response(StatusCode::NOT_FOUND, ""));
        };
        let message =
            format!("answered the ACME HTTP-01 challenge for token {shown_token}... ({})", client.to_canonical());
        self.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
        let mut answer = response(StatusCode::OK, key_authorization);
        let content_type = HeaderValue::from_static("application/octet-stream");
        answer.headers_mut().insert(header::CONTENT_TYPE, content_type);
        Ok(answer)
    }

    fn debug(&self, message: impl FnOnce() -> String) {
        if self.log.is_enabled(LogLevel::Debug) {
            self.log.write(LogLevel::Debug, LOG_SOURCE, &message(), None);
        }
    }
}

fn response(status: StatusCode, body: impl Into<Bytes>) -> Response<Full<Bytes>> {
    let mut response = Response::new(Full::new(body.into()));
    *response.status_mut() = status;
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

fn shown(path: &str) -> String {
    let is_cut = path.chars().nth(MAX_SHOWN_PATH).is_some();
    let printable = path.chars().take(MAX_SHOWN_PATH).map(|c| if matches!(c, ' '..='~') { c } else { '?' });
    printable.chain(is_cut.then_some("...").unwrap_or_default().chars()).collect()
}
