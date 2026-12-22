use std::io;
use std::net::IpAddr;
use std::sync::{Arc, Weak};
use std::time::Duration;

use bytes::Bytes;
use http::header::{HOST, HeaderValue};
use http::{HeaderMap, Method, Request, Uri};
use http_body_util::Full;
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::{ClientConfig, RootCertStore};
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsConnector;
use url::{Host, Position, Url};

use crate::connection::{Connection, Message, SendFailure};
use crate::error::HttpError;
use crate::host_resolver::{HostResolver, SystemHostResolver};
use crate::pool::Pool;
use crate::reach::Reach;
use crate::response::{HttpResponse, Lease, ResponseBody};
use crate::target::Target;

#[derive(Debug, Clone, Copy)]
pub struct HttpClientOptions {
    pub connect_timeout: Duration,
    pub idle_timeout: Duration,
    pub max_connection_age: Duration,
    pub max_idle_per_target: usize,
}

impl Default for HttpClientOptions {
    fn default() -> Self {
        Self {
            connect_timeout: Duration::from_secs(10),
            idle_timeout: Duration::from_secs(30),
            max_connection_age: Duration::from_secs(2 * 60),
            max_idle_per_target: 8,
        }
    }
}

#[derive(Debug, Clone)]
pub struct HttpRequest<'a> {
    pub method: Method,
    pub url: &'a Url,
    pub headers: HeaderMap,
    pub body: Bytes,
    pub reach: Reach,
}

#[derive(Clone)]
pub struct HttpClient {
    resolver: Arc<dyn HostResolver>,
    tls: TlsConnector,
    pool: Arc<Pool>,
    connect_timeout: Duration,
}

impl HttpClient {
    pub fn start(roots: RootCertStore, options: HttpClientOptions) -> Result<Self, rustls::Error> {
        Self::start_with_resolver(roots, options, Arc::new(SystemHostResolver))
    }

    pub fn start_with_resolver(
        roots: RootCertStore,
        options: HttpClientOptions,
        resolver: Arc<dyn HostResolver>,
    ) -> Result<Self, rustls::Error> {
        let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let HttpClientOptions { connect_timeout, idle_timeout, max_connection_age, max_idle_per_target } = options;
        let pool = Arc::new(Pool::new(idle_timeout, max_connection_age, max_idle_per_target));
        tokio::spawn(close_expired_regularly(Arc::downgrade(&pool), idle_timeout));
        Ok(Self { resolver, tls: TlsConnector::from(Arc::new(config)), pool, connect_timeout })
    }

    pub async fn send(&self, request: HttpRequest<'_>) -> Result<HttpResponse, HttpError> {
        let target = Target::of(request.url, request.reach.clone())?;
        let mut message = message_of(request)?;
        while let Some(mut connection) = self.pool.take(&target) {
            match connection.send(message).await {
                Ok(response) => return Ok(self.answer(response, connection, target)),
                Err(SendFailure::NotSent(unsent)) => message = *unsent,
                Err(SendFailure::Failed(error)) => return Err(error),
            }
        }

        let mut connection = self.connect(&target).await?;
        match connection.send(message).await {
            Ok(response) => Ok(self.answer(response, connection, target)),
            Err(SendFailure::Failed(error)) => Err(error),
            Err(SendFailure::NotSent(_)) => {
                Err(HttpError::ConnectFailed(io::ErrorKind::ConnectionAborted.into()))
            }
        }
    }

    fn answer(
        &self,
        response: http::Response<hyper::body::Incoming>,
        connection: Connection,
        target: Target,
    ) -> HttpResponse {
        let (head, incoming) = response.into_parts();
        let lease = Lease { connection, target, pool: Arc::clone(&self.pool) };
        HttpResponse { status: head.status, headers: head.headers, body: ResponseBody::new(incoming, lease) }
    }

    async fn connect(&self, target: &Target) -> Result<Connection, HttpError> {
        let mut last_error = io::ErrorKind::AddrNotAvailable.into();
        for address in self.addresses_of(target).await? {
            match self.in_time(TcpStream::connect((address, target.port))).await {
                Ok(stream) => return self.set_up(target, stream).await,
                Err(error) => last_error = error,
            }
        }

        Err(HttpError::ConnectFailed(last_error))
    }

    async fn set_up(&self, target: &Target, stream: TcpStream) -> Result<Connection, HttpError> {
        stream.set_nodelay(true).map_err(HttpError::ConnectFailed)?;
        if !target.is_encrypted {
            return Connection::start(stream).await;
        }

        let handshake = self.tls.connect(target.server_name()?, stream);
        let stream = self.in_time(handshake).await.map_err(HttpError::HandshakeFailed)?;
        Connection::start(stream).await
    }

    async fn addresses_of(&self, target: &Target) -> Result<Vec<IpAddr>, HttpError> {
        let mut addresses = match (&target.host, target.literal_address()) {
            (Host::Domain(name), _) => {
                self.in_time(self.resolver.resolve(name)).await.map_err(HttpError::ConnectFailed)?
            }
            (_, literal) => literal.into_iter().collect(),
        };
        addresses.retain(|address| target.reach.includes(*address));
        if addresses.is_empty() { Err(HttpError::AddressRefused) } else { Ok(addresses) }
    }

    async fn in_time<T>(&self, work: impl Future<Output = io::Result<T>>) -> io::Result<T> {
        timeout(self.connect_timeout, work).await.unwrap_or_else(|_| Err(io::ErrorKind::TimedOut.into()))
    }
}

fn message_of(request: HttpRequest<'_>) -> Result<Message, HttpError> {
    let url = request.url;
    let path = Uri::try_from(&url[Position::BeforePath..Position::AfterQuery]);
    let host = HeaderValue::from_str(&url[Position::BeforeHost..Position::AfterPort]);
    let mut message = Request::new(Full::new(request.body));
    *message.method_mut() = request.method;
    *message.uri_mut() = path.map_err(|_| HttpError::InvalidRequest)?;
    *message.headers_mut() = request.headers;
    message.headers_mut().insert(HOST, host.map_err(|_| HttpError::InvalidRequest)?);
    Ok(message)
}

async fn close_expired_regularly(pool: Weak<Pool>, interval: Duration) {
    loop {
        tokio::time::sleep(interval).await;
        let Some(pool) = pool.upgrade() else {
            return;
        };
        pool.close_expired();
    }
}
