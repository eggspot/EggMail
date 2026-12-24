use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::io::{self, Write};
use std::net::SocketAddr;
use std::ops::Deref;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::listening::listen;
use eggmail_core::memory::{MemoryBudget, NetworkBudgets};
use eggmail_core::proxy_header::client_behind;
use eggmail_core::{Clock, ConnectionLimits, ConnectionPermit, LogLevel, MtaLog, ServerPhase as Phase};
use eggmail_tls::server_acceptor;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

use crate::conversation::converse;
use crate::mail_gate::MailGate;
use crate::metrics;
use crate::options::{ListenerMode, ListenerOptions, ServerOptions};
use crate::service::SmtpService;

const LOG_SOURCE: &str = "smtp.server";
const TOO_MANY_CONNECTIONS: &[u8] = b"421 4.7.0 Too many connections\r\n";
const PAUSE_AFTER_FAILED_ACCEPT: Duration = Duration::from_millis(50);
const TIME_TO_STOP: Duration = Duration::from_secs(5);

type Permits = (Option<OwnedSemaphorePermit>, ConnectionPermit);

#[derive(Debug)]
pub enum StartError {
    MissingCertificates { listener: String },
    Tls(rustls::Error),
    Listen { listener: String, address: SocketAddr, source: io::Error },
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingCertificates { listener } => {
                write!(f, "listener '{listener}' needs TLS but no certificates are configured")
            }
            Self::Tls(error) => write!(f, "TLS cannot be set up: {error}"),
            Self::Listen { listener, address, source } => {
                write!(f, "listener '{listener}' cannot listen on {address}: {source}")
            }
        }
    }
}

impl Error for StartError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::MissingCertificates { .. } => None,
            Self::Tls(error) => Some(error),
            Self::Listen { source, .. } => Some(source),
        }
    }
}

pub(crate) struct Shared<S> {
    pub(crate) service: S,
    common: Arc<Common>,
}

impl<S> Deref for Shared<S> {
    type Target = Common;

    fn deref(&self) -> &Common {
        &self.common
    }
}

pub(crate) struct Common {
    pub(crate) options: ServerOptions,
    pub(crate) tls: Option<TlsAcceptor>,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) log: Arc<dyn MtaLog>,
    pub(crate) memory: Arc<MemoryBudget>,
    connections: Arc<ConnectionLimits>,
}

impl Common {
    pub(crate) fn is_accepting_mail(&self) -> bool {
        self.options.mail_gate.is_open()
    }
}

pub(crate) struct Listener {
    pub(crate) options: ListenerOptions,
    pub(crate) memory: Option<Arc<MemoryBudget>>,
    pub(crate) network_memory: Option<Arc<NetworkBudgets>>,
    connections: Option<Arc<Semaphore>>,
}

impl Listener {
    fn new(options: ListenerOptions) -> Self {
        Self {
            memory: options.max_memory.map(|limit| Arc::new(MemoryBudget::new(limit))),
            network_memory: options.max_memory_per_network.map(|limit| Arc::new(NetworkBudgets::new(limit))),
            connections: options.max_connections.map(|limit| Arc::new(Semaphore::new(limit))),
            options,
        }
    }

    fn admit(&self) -> Option<Option<OwnedSemaphorePermit>> {
        match &self.connections {
            Some(connections) => Arc::clone(connections).try_acquire_owned().ok().map(Some),
            None => Some(None),
        }
    }
}

pub struct SmtpServer {
    common: Arc<Common>,
    addresses: BTreeMap<String, SocketAddr>,
    accept_loops: Vec<JoinHandle<()>>,
    phase: watch::Sender<Phase>,
}

impl SmtpServer {
    pub fn start<S: SmtpService>(
        options: ServerOptions,
        service: S,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Result<Self, StartError> {
        let tls = options.certificates.clone().map(server_acceptor).transpose().map_err(StartError::Tls)?;
        let sockets =
            options.listeners.iter().map(|listener| open(listener, tls.is_some())).collect::<Result<Vec<_>, _>>()?;
        let common = Arc::new(Common {
            tls,
            clock,
            log,
            memory: Arc::new(MemoryBudget::new(options.max_memory)),
            connections: ConnectionLimits::new(options.max_connections, options.max_connections_per_network),
            options,
        });
        let shared = Arc::new(Shared { service, common: Arc::clone(&common) });
        let (phase, _) = watch::channel(Phase::Running);
        let mut addresses = BTreeMap::new();
        let mut accept_loops = Vec::new();
        for (options, (socket, address)) in common.options.listeners.iter().zip(sockets) {
            addresses.insert(options.name.clone(), address);
            let listener = Arc::new(Listener::new(options.clone()));
            accept_loops.push(tokio::spawn(accept(Arc::clone(&shared), listener, socket, phase.subscribe())));
        }

        Ok(Self { common, addresses, accept_loops, phase })
    }

    pub fn address_of(&self, listener: &str) -> Option<SocketAddr> {
        self.addresses.get(listener).copied()
    }

    pub fn addresses(&self) -> impl Iterator<Item = (&str, SocketAddr)> {
        self.addresses.iter().map(|(listener, address)| (listener.as_str(), *address))
    }

    pub fn open_connections(&self) -> usize {
        self.common.connections.open_connections()
    }

    pub fn memory(&self) -> &MemoryBudget {
        &self.common.memory
    }

    pub fn mail_gate(&self) -> &MailGate {
        &self.common.options.mail_gate
    }

    pub async fn stop(mut self, grace: Duration) {
        self.mail_gate().close();
        self.phase.send_replace(Phase::Closing);
        if timeout(grace, self.sessions_ended()).await.is_ok() {
            return;
        }

        self.phase.send_replace(Phase::Stopping);
        if timeout(TIME_TO_STOP, self.sessions_ended()).await.is_err() {
            self.accept_loops.iter().for_each(JoinHandle::abort);
        }
    }

    async fn sessions_ended(&mut self) {
        while let Some(accept_loop) = self.accept_loops.last_mut() {
            let _ = accept_loop.await;
            self.accept_loops.pop();
        }
    }
}

fn open(options: &ListenerOptions, has_certificates: bool) -> Result<(TcpListener, SocketAddr), StartError> {
    let listener = options.name.clone();
    if options.mode != ListenerMode::Plain && !has_certificates {
        return Err(StartError::MissingCertificates { listener });
    }

    let address = SocketAddr::new(options.address, options.port);
    listen(address)
        .and_then(|socket| socket.local_addr().map(|address| (socket, address)))
        .map_err(|source| StartError::Listen { listener, address, source })
}

async fn accept<S: SmtpService>(
    shared: Arc<Shared<S>>,
    listener: Arc<Listener>,
    socket: TcpListener,
    mut phase: watch::Receiver<Phase>,
) {
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            () = Phase::Closing.reached(&mut phase) => break,
            Some(ended) = sessions.join_next() => log_panic(&shared, ended),
            accepted = socket.accept() => match accepted {
                Ok((stream, remote)) => start_session(&shared, &listener, stream, remote, &phase, &mut sessions),
                Err(error) => {
                    let message = format!("accept failed on {}", listener.options.name);
                    shared.log.write(LogLevel::Warning, LOG_SOURCE, &message, Some(&error));
                    tokio::time::sleep(PAUSE_AFTER_FAILED_ACCEPT).await;
                }
            },
        }
    }

    drop(socket);
    while let Some(ended) = sessions.join_next().await {
        log_panic(&shared, ended);
    }
}

fn start_session<S: SmtpService>(
    shared: &Arc<Shared<S>>,
    listener: &Arc<Listener>,
    stream: TcpStream,
    remote: SocketAddr,
    phase: &watch::Receiver<Phase>,
    sessions: &mut JoinSet<()>,
) {
    let _ = stream.set_nodelay(true);
    let (shared, listener, phase) = (Arc::clone(shared), Arc::clone(listener), phase.clone());
    let is_proxy = shared.options.proxy_networks.iter().any(|network| network.contains(remote.ip().to_canonical()));
    if is_proxy {
        sessions.spawn(async move {
            match client_behind(&stream, remote).await {
                Ok(client) => {
                    let permits = admit(&shared, &listener, client);
                    converse_when_admitted(shared, listener, stream, client, phase, permits).await;
                }
                Err(_) => metrics::REFUSED_CONNECTIONS.add(1),
            }
        });
        return;
    }

    let permits = admit(&shared, &listener, remote);
    if permits.is_none() {
        refuse(stream);
        return;
    }

    sessions.spawn(converse_when_admitted(shared, listener, stream, remote, phase, permits));
}

async fn converse_when_admitted<S: SmtpService>(
    shared: Arc<Shared<S>>,
    listener: Arc<Listener>,
    stream: TcpStream,
    remote: SocketAddr,
    phase: watch::Receiver<Phase>,
    permits: Option<Permits>,
) {
    let Some(permits) = permits else {
        refuse(stream);
        return;
    };
    converse(shared, listener, stream, remote, phase).await;
    drop(permits);
}

fn refuse(stream: TcpStream) {
    metrics::REFUSED_CONNECTIONS.add(1);
    if let Ok(mut stream) = stream.into_std() {
        let _ = stream.write_all(TOO_MANY_CONNECTIONS);
    }
}

fn admit(shared: &Common, listener: &Listener, remote: SocketAddr) -> Option<Permits> {
    let place_at_listener = listener.admit()?;
    let place_at_server = shared.connections.admit(remote.ip())?;
    Some((place_at_listener, place_at_server))
}

fn log_panic(shared: &Common, ended: Result<(), tokio::task::JoinError>) {
    if let Err(error) = ended {
        shared.log.write(LogLevel::Error, LOG_SOURCE, "a session failed", Some(&error));
    }
}
