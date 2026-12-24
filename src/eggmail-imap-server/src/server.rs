use std::error::Error;
use std::fmt;
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::listening::listen;
use eggmail_core::memory::{MemoryBudget, NetworkBudgets};
use eggmail_core::proxy_header::client_behind;
use eggmail_core::{Clock, ConnectionLimits, ConnectionPermit, LogLevel, MemoryShare, MtaLog, ServerPhase as Phase};
use eggmail_tls::server_acceptor;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::watch;
use tokio::task::{JoinError, JoinHandle, JoinSet};
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;

use crate::metrics;
use crate::options::ImapOptions;
use crate::service::ImapService;
use crate::session::converse;

pub(crate) const LOG_SOURCE: &str = "imap.server";
const PAUSE_AFTER_FAILED_ACCEPT: Duration = Duration::from_millis(50);
const TIME_TO_STOP: Duration = Duration::from_secs(5);

#[derive(Debug)]
pub enum StartError {
    Tls(rustls::Error),
    Listen { address: SocketAddr, source: io::Error },
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tls(error) => write!(f, "TLS cannot be set up: {error}"),
            Self::Listen { address, source } => write!(f, "IMAP cannot listen on {address}: {source}"),
        }
    }
}

impl Error for StartError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Tls(error) => Some(error),
            Self::Listen { source, .. } => Some(source),
        }
    }
}

pub(crate) struct Common {
    pub(crate) options: ImapOptions,
    pub(crate) tls: TlsAcceptor,
    pub(crate) clock: Arc<dyn Clock>,
    pub(crate) log: Arc<dyn MtaLog>,
    memory: Arc<MemoryBudget>,
    network_memory: Arc<NetworkBudgets>,
    connections: Arc<ConnectionLimits>,
}

impl Common {
    pub(crate) fn memory_for(&self, client: SocketAddr) -> MemoryShare {
        MemoryShare::new(Arc::clone(&self.memory), None, Some(Arc::clone(&self.network_memory)), client.ip())
    }
}

pub struct ImapServer {
    common: Arc<Common>,
    address: SocketAddr,
    accept_loop: JoinHandle<()>,
    phase: watch::Sender<Phase>,
}

impl ImapServer {
    pub fn start<S: ImapService>(
        options: ImapOptions,
        service: S,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
    ) -> Result<Self, StartError> {
        let tls = server_acceptor(Arc::clone(&options.certificates)).map_err(StartError::Tls)?;
        let address = SocketAddr::new(options.address, options.port);
        let (socket, address) = listen(address)
            .and_then(|socket| socket.local_addr().map(|address| (socket, address)))
            .map_err(|source| StartError::Listen { address, source })?;
        let common = Arc::new(Common {
            tls,
            clock,
            log,
            memory: Arc::new(MemoryBudget::new(options.max_memory)),
            network_memory: Arc::new(NetworkBudgets::new(options.max_memory_per_network)),
            connections: ConnectionLimits::new(options.max_connections, options.max_connections_per_network),
            options,
        });
        let (phase, _) = watch::channel(Phase::Running);
        let accept_loop = tokio::spawn(accept(Arc::clone(&common), Arc::new(service), socket, phase.subscribe()));
        Ok(Self { common, address, accept_loop, phase })
    }

    pub fn address(&self) -> SocketAddr {
        self.address
    }

    pub fn open_connections(&self) -> usize {
        self.common.connections.open_connections()
    }

    pub fn memory(&self) -> &MemoryBudget {
        &self.common.memory
    }

    pub async fn stop(mut self, grace: Duration) {
        self.phase.send_replace(Phase::Closing);
        if timeout(grace, &mut self.accept_loop).await.is_ok() {
            return;
        }

        self.phase.send_replace(Phase::Stopping);
        if timeout(TIME_TO_STOP, &mut self.accept_loop).await.is_err() {
            self.accept_loop.abort();
        }
    }
}

async fn accept<S: ImapService>(
    common: Arc<Common>,
    service: Arc<S>,
    socket: TcpListener,
    mut phase: watch::Receiver<Phase>,
) {
    let mut sessions = JoinSet::new();
    loop {
        tokio::select! {
            () = Phase::Closing.reached(&mut phase) => break,
            Some(ended) = sessions.join_next() => log_panic(&common, ended),
            accepted = socket.accept() => match accepted {
                Ok((stream, remote)) => start_session(&common, &service, stream, remote, &phase, &mut sessions),
                Err(error) => {
                    common.log.write(LogLevel::Warning, LOG_SOURCE, "accept failed", Some(&error));
                    tokio::time::sleep(PAUSE_AFTER_FAILED_ACCEPT).await;
                }
            },
        }
    }

    drop(socket);
    while let Some(ended) = sessions.join_next().await {
        log_panic(&common, ended);
    }
}

fn start_session<S: ImapService>(
    common: &Arc<Common>,
    service: &Arc<S>,
    stream: TcpStream,
    remote: SocketAddr,
    phase: &watch::Receiver<Phase>,
    sessions: &mut JoinSet<()>,
) {
    let remote = SocketAddr::new(remote.ip().to_canonical(), remote.port());
    let _ = stream.set_nodelay(true);
    let (common, service, phase) = (Arc::clone(common), Arc::clone(service), phase.clone());
    if common.options.proxy_networks.iter().any(|network| network.contains(remote.ip())) {
        sessions.spawn(async move {
            match client_behind(&stream, remote).await {
                Ok(client) => {
                    let client = SocketAddr::new(client.ip().to_canonical(), client.port());
                    let permit = common.connections.admit(client.ip());
                    converse_when_admitted(common, service, stream, client, phase, permit).await;
                }
                Err(_) => metrics::REFUSED_CONNECTIONS.add(1),
            }
        });
        return;
    }

    let permit = common.connections.admit(remote.ip());
    if permit.is_none() {
        metrics::REFUSED_CONNECTIONS.add(1);
        return;
    }

    sessions.spawn(converse_when_admitted(common, service, stream, remote, phase, permit));
}

async fn converse_when_admitted<S: ImapService>(
    common: Arc<Common>,
    service: Arc<S>,
    stream: TcpStream,
    remote: SocketAddr,
    phase: watch::Receiver<Phase>,
    permit: Option<ConnectionPermit>,
) {
    let Some(permit) = permit else {
        metrics::REFUSED_CONNECTIONS.add(1);
        return;
    };
    converse(common, service, stream, remote, phase).await;
    drop(permit);
}

fn log_panic(common: &Common, ended: Result<(), JoinError>) {
    if let Err(error) = ended {
        common.log.write(LogLevel::Error, LOG_SOURCE, "a session failed", Some(&error));
    }
}
