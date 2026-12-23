use std::convert::Infallible;
use std::error::Error;
use std::fmt;
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Body;
use axum::response::Response;
use eggmail_core::connection_limits::{ConnectionLimits, ConnectionPermit};
use eggmail_core::listening::listen;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::{AbortSignal, AbortSwitch};
use http::Request;
use hyper::body::{Body as _, Incoming};
use hyper::server::conn::{http1, http2};
use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo, TokioTimer};
use hyper_util::server::graceful::{GracefulConnection, GracefulShutdown, Watcher};
use rustls::ServerConfig;
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::server::ResolvesServerCert;
use rustls::version::{TLS12, TLS13};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::{Instant, sleep, timeout};
use tokio_rustls::TlsAcceptor;
use tower::ServiceExt as _;

use super::pauses::{Upload, WatchedStream};
use super::trusted_proxies::TrustedProxies;
use crate::api::call::ClientConnection;

const LOG_SOURCE: &str = "http";
const HTTP_2: &[u8] = b"h2";
const HTTP_1: &[u8] = b"http/1.1";
const PAUSE_AFTER_FAILED_ACCEPT: Duration = Duration::from_millis(50);
const BETWEEN_WARNINGS: Duration = Duration::from_mins(1);

#[derive(Debug, Clone)]
pub struct WebServerOptions {
    pub http: SocketAddr,
    pub https: Option<SocketAddr>,
    pub admin_keys: Option<SocketAddr>,
    pub trusted_proxies: TrustedProxies,
    pub limits: WebLimits,
}

#[derive(Debug, Clone)]
pub struct WebLimits {
    pub max_connections: usize,
    pub max_head_bytes: usize,
    pub max_streams: u32,
    pub handshake_timeout: Duration,
    pub idle_timeout: Duration,
    pub ping_interval: Duration,
    pub longest_pause: Duration,
}

impl Default for WebLimits {
    fn default() -> Self {
        Self {
            max_connections: 10_000,
            max_head_bytes: 32 * 1024,
            max_streams: 128,
            handshake_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(130),
            ping_interval: Duration::from_secs(30),
            longest_pause: Duration::from_secs(30),
        }
    }
}

#[derive(Debug)]
pub enum WebStartError {
    Tls(rustls::Error),
    Listen { address: SocketAddr, source: io::Error },
}

impl fmt::Display for WebStartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tls(error) => write!(f, "TLS cannot be set up for the dashboard and the API: {error}"),
            Self::Listen { address, source } => {
                write!(f, "the dashboard and the API cannot listen on {address}: {source}")
            }
        }
    }
}

impl Error for WebStartError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Tls(error) => Some(error),
            Self::Listen { source, .. } => Some(source),
        }
    }
}

pub struct WebServer {
    http_address: SocketAddr,
    https_address: Option<SocketAddr>,
    admin_key_address: Option<SocketAddr>,
    stopping: AbortSwitch,
    entrances: Vec<JoinHandle<()>>,
}

impl WebServer {
    pub fn start(
        options: &WebServerOptions,
        site: Router,
        certificates: Arc<dyn ResolvesServerCert>,
        log: Arc<dyn MtaLog>,
    ) -> Result<Self, WebStartError> {
        let (http, http_address) = open(options.http)?;
        let https = options.https.map(open).transpose()?;
        let https_address = https.as_ref().map(|(_, address)| *address);
        let admin_keys = options.admin_keys.map(open).transpose()?;
        let admin_key_address = admin_keys.as_ref().map(|(_, address)| *address);
        let connections = ConnectionLimits::new(options.limits.max_connections, options.limits.max_connections);
        let entrance = |tls, is_for_admin_keys| {
            let (site, limits) = (site.clone(), options.limits.clone());
            let trusted_proxies = options.trusted_proxies.clone();
            let (connections, log) = (Arc::clone(&connections), Arc::clone(&log));
            Arc::new(Entrance { site, limits, tls, is_for_admin_keys, trusted_proxies, connections, log })
        };
        let stopping = AbortSwitch::default();
        let mut entrances = vec![tokio::spawn(entrance(None, false).accept(http, stopping.signal()))];
        if let Some((listener, _)) = https {
            let tls = tls_acceptor(certificates).map_err(WebStartError::Tls)?;
            entrances.push(tokio::spawn(entrance(Some(tls), false).accept(listener, stopping.signal())));
        }

        if let Some((listener, _)) = admin_keys {
            entrances.push(tokio::spawn(entrance(None, true).accept(listener, stopping.signal())));
        }

        Ok(Self { http_address, https_address, admin_key_address, stopping, entrances })
    }

    pub fn http_address(&self) -> SocketAddr {
        self.http_address
    }

    pub fn https_address(&self) -> Option<SocketAddr> {
        self.https_address
    }

    pub fn admin_key_address(&self) -> Option<SocketAddr> {
        self.admin_key_address
    }

    pub async fn stop(mut self, grace: Duration) {
        self.stopping.abort();
        let finished = async {
            for entrance in &mut self.entrances {
                let _ = entrance.await;
            }
        };
        if timeout(grace, finished).await.is_err() {
            self.entrances.iter().for_each(JoinHandle::abort);
        }
    }
}

impl Drop for WebServer {
    fn drop(&mut self) {
        self.entrances.iter().for_each(JoinHandle::abort);
    }
}

fn open(address: SocketAddr) -> Result<(TcpListener, SocketAddr), WebStartError> {
    let bound = listen(address).and_then(|listener| Ok((listener.local_addr()?, listener)));
    let (address, listener) = bound.map_err(|source| WebStartError::Listen { address, source })?;
    Ok((listener, address))
}

fn tls_acceptor(certificates: Arc<dyn ResolvesServerCert>) -> Result<TlsAcceptor, rustls::Error> {
    let mut config = ServerConfig::builder_with_provider(Arc::new(default_provider()))
        .with_protocol_versions(&[&TLS13, &TLS12])?
        .with_no_client_auth()
        .with_cert_resolver(certificates);
    config.alpn_protocols = vec![HTTP_2.to_vec(), HTTP_1.to_vec()];
    Ok(TlsAcceptor::from(Arc::new(config)))
}

struct Entrance {
    site: Router,
    limits: WebLimits,
    tls: Option<TlsAcceptor>,
    is_for_admin_keys: bool,
    trusted_proxies: TrustedProxies,
    connections: Arc<ConnectionLimits>,
    log: Arc<dyn MtaLog>,
}

impl Entrance {
    async fn accept(self: Arc<Self>, listener: TcpListener, stopping: AbortSignal) {
        let graceful = GracefulShutdown::new();
        let mut conversations = JoinSet::new();
        let mut last_warning: Option<Instant> = None;
        loop {
            tokio::select! {
                () = stopping.requested() => break,
                accepted = listener.accept() => match accepted {
                    Ok((stream, client)) => {
                        if let Some(permit) = self.connections.admit(client.ip()) {
                            let entrance = Arc::clone(&self);
                            conversations.spawn(entrance.converse(stream, client.ip(), graceful.watcher(), permit));
                        }
                    }
                    Err(error) => {
                        if last_warning.is_none_or(|warned| warned.elapsed() >= BETWEEN_WARNINGS) {
                            last_warning = Some(Instant::now());
                            let message = "could not accept an HTTP connection; continuing (logged once a minute)";
                            self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
                        }

                        sleep(PAUSE_AFTER_FAILED_ACCEPT).await;
                    }
                },
                Some(_) = conversations.join_next() => {}
            }
        }

        drop(listener);
        graceful.shutdown().await;
    }

    async fn converse(self: Arc<Self>, stream: TcpStream, client: IpAddr, watcher: Watcher, _permit: ConnectionPermit) {
        let _ = stream.set_nodelay(true);
        let client = ClientConnection {
            address: client.to_canonical(),
            is_encrypted: self.tls.is_some(),
            is_on_admin_key_port: self.is_for_admin_keys,
        };
        let Some(tls) = &self.tls else {
            return self.speak_http_1(stream, client, watcher).await;
        };
        let handshake = timeout(self.limits.handshake_timeout, tls.accept(stream)).await;
        let Ok(Ok(stream)) = handshake else {
            return;
        };
        if stream.get_ref().1.alpn_protocol() == Some(HTTP_2) {
            self.speak_http_2(stream, client, watcher).await;
        } else {
            self.speak_http_1(stream, client, watcher).await;
        }
    }

    async fn speak_http_1<S>(&self, stream: S, client: ClientConnection, watcher: Watcher)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let stream = WatchedStream::new(stream, None, self.limits.longest_pause);
        let conversation = http1::Builder::new()
            .timer(TokioTimer::new())
            .header_read_timeout(self.limits.idle_timeout)
            .max_buf_size(self.limits.max_head_bytes)
            .serve_connection(TokioIo::new(stream), service_fn(|request| self.answer(request, client)));
        self.finish(conversation, watcher).await;
    }

    async fn speak_http_2<S>(self: Arc<Self>, stream: S, client: ClientConnection, watcher: Watcher)
    where
        S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
    {
        let longest_silence = 2 * self.limits.ping_interval;
        let stream = WatchedStream::new(stream, Some(longest_silence), self.limits.longest_pause);
        let entrance = Arc::clone(&self);
        let conversation = http2::Builder::new(TokioExecutor::new())
            .timer(TokioTimer::new())
            .keep_alive_interval(self.limits.ping_interval)
            .keep_alive_timeout(self.limits.ping_interval)
            .max_concurrent_streams(self.limits.max_streams)
            .max_header_list_size(u32::try_from(self.limits.max_head_bytes).unwrap_or(u32::MAX))
            .serve_connection(TokioIo::new(stream), service_fn(move |request| entrance.answer(request, client)));
        self.finish(conversation, watcher).await;
    }

    async fn finish<C: GracefulConnection<Error = hyper::Error>>(&self, conversation: C, watcher: Watcher) {
        if let Err(error) = watcher.watch(conversation).await
            && self.log.is_enabled(LogLevel::Debug)
        {
            self.log.write(LogLevel::Debug, LOG_SOURCE, "a client broke off", Some(&error));
        }
    }

    fn answer(
        &self,
        request: Request<Incoming>,
        client: ClientConnection,
    ) -> impl Future<Output = Result<Response, Infallible>> + Send + use<> {
        let longest_pause = self.limits.longest_pause;
        let mut request = request.map(|body| {
            if body.is_end_stream() { Body::empty() } else { Body::new(Upload::new(body, longest_pause)) }
        });
        let client = self.trusted_proxies.client_behind(client, request.headers());
        request.extensions_mut().insert(client);
        self.site.clone().oneshot(request)
    }
}
