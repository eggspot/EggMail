use std::io;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::Clock;
use eggmail_smtp_protocol::sasl::encode_base64;
use eggmail_smtp_protocol::{Capabilities, PlainCredentials, Reply};
use eggmail_tls::{NegotiatedTls, PeerReport, PeerVerifier, TlsUse, TrustStore};
use tokio::net::{TcpSocket, TcpStream};
use tokio::time::timeout;

use crate::channel::Channel;
use crate::error::{ClientError, ClientErrorKind, Stage};
use crate::metrics;
use crate::options::ClientOptions;
use crate::target::{Credentials, Target, TlsStart};

pub(crate) const CLOSING_CODE: u16 = 421;

const HELLO_NOT_UNDERSTOOD: [u16; 4] = [500, 501, 502, 504];
const MORE_CREDENTIALS_WANTED: u16 = 334;
const ALIVE_TIMEOUT: Duration = Duration::from_secs(10);
const QUIT_TIMEOUT: Duration = Duration::from_secs(5);
const NO_KNOWN_MECHANISM: Reply = Reply::fixed(504, Some("5.5.4"), "No supported AUTH mechanism offered");

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TlsSession {
    pub negotiated: Option<NegotiatedTls>,
    pub peer: Option<PeerReport>,
    pub was_offered: bool,
    pub fell_back_to_plaintext: bool,
}

impl TlsSession {
    pub fn is_encrypted(&self) -> bool {
        self.negotiated.is_some()
    }

    pub fn is_verified(&self) -> bool {
        self.is_encrypted() && self.peer.as_ref().is_some_and(|peer| peer.is_verified)
    }
}

pub struct SmtpConnection {
    target: Target,
    pub(crate) options: Arc<ClientOptions>,
    clock: Arc<dyn Clock>,
    pub(crate) channel: Channel,
    pub(crate) capabilities: Capabilities,
    tls: TlsSession,
    local_address: Option<IpAddr>,
    last_used_at: Duration,
    message_count: usize,
    pub(crate) end_of_data_started: bool,
    pub(crate) is_in_step: bool,
}

impl SmtpConnection {
    pub async fn connect(
        target: Target,
        options: Arc<ClientOptions>,
        trust: &TrustStore,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, ClientError> {
        let stream = match timeout(options.connect_timeout, open(&target)).await {
            Ok(Ok(stream)) => stream,
            Ok(Err(error)) => return Err(ClientError::new(Stage::Connect, ClientErrorKind::Broken(error))),
            Err(_) => return Err(ClientError::new(Stage::Connect, ClientErrorKind::TimedOut)),
        };
        let local_address = stream.local_addr().ok().map(|address| address.ip());
        let mut connection = Self {
            target,
            options,
            channel: Channel::new(stream),
            capabilities: Capabilities::default(),
            tls: TlsSession::default(),
            local_address,
            last_used_at: clock.monotonic(),
            clock,
            message_count: 0,
            end_of_data_started: false,
            is_in_step: false,
        };
        match connection.set_up(trust).await {
            Ok(()) => {
                metrics::CONNECTIONS.add(1);
                Ok(connection)
            }
            Err(error) => Err(ClientError { local_address, ..error }),
        }
    }

    pub fn target(&self) -> &Target {
        &self.target
    }

    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    pub fn tls(&self) -> &TlsSession {
        &self.tls
    }

    pub fn local_address(&self) -> Option<IpAddr> {
        self.local_address
    }

    pub fn message_count(&self) -> usize {
        self.message_count
    }

    pub fn end_of_data_started(&self) -> bool {
        self.end_of_data_started
    }

    pub fn is_reusable(&self) -> bool {
        self.is_in_step
    }

    pub(crate) fn idle_time(&self) -> Duration {
        self.clock.elapsed_since(self.last_used_at)
    }

    pub async fn quit(mut self) {
        if !self.is_in_step {
            return;
        }

        let _ = timeout(QUIT_TIMEOUT, async {
            if self.command(Stage::Idle, "QUIT").await.is_ok() {
                self.channel.shut_down().await;
            }
        })
        .await;
    }

    pub(crate) async fn is_alive(&mut self) -> bool {
        if !self.is_in_step {
            return false;
        }

        self.is_in_step = false;
        self.channel.write_line("NOOP");
        let reply = self.channel.next_reply(Stage::Idle, ALIVE_TIMEOUT).await;
        self.is_in_step = reply.is_ok_and(|reply| reply.is_positive_completion()) && !self.channel.has_unread();
        self.is_in_step
    }

    pub(crate) async fn reset(&mut self) -> Result<(), ClientError> {
        self.is_in_step = false;
        let reply = self.command(Stage::Idle, "RSET").await?;
        self.is_in_step = reply.is_positive_completion() && !self.channel.has_unread();
        Ok(())
    }

    pub(crate) fn count_message(&mut self) {
        self.message_count += 1;
        self.last_used_at = self.clock.monotonic();
    }

    pub(crate) async fn command(&mut self, stage: Stage, line: &str) -> Result<Reply, ClientError> {
        self.channel.write_line(line);
        self.channel.next_reply(stage, self.options.command_timeout).await
    }

    async fn set_up(&mut self, trust: &TrustStore) -> Result<(), ClientError> {
        let uses_tls = self.target.tls.tls != TlsUse::Disabled;
        if uses_tls && self.target.tls_start == TlsStart::Immediately {
            self.encrypt(trust).await?;
        }

        let greeting = self.channel.next_reply(Stage::Greeting, self.options.greeting_timeout).await?;
        accepted(Stage::Greeting, greeting)?;
        self.say_hello().await?;
        if uses_tls && !self.tls.is_encrypted() {
            self.upgrade(trust).await?;
        }

        if let Some(credentials) = self.target.credentials.clone() {
            self.authenticate(credentials).await?;
        }

        self.is_in_step = !self.channel.has_unread();
        Ok(())
    }

    async fn say_hello(&mut self) -> Result<(), ClientError> {
        let host_name = self.target.host_name.as_ref().unwrap_or(&self.options.host_name).clone();
        let hello = format!("EHLO {host_name}");
        let reply = self.command(Stage::Hello, &hello).await?;
        if HELLO_NOT_UNDERSTOOD.contains(&reply.code()) {
            let hello = format!("HELO {host_name}");
            accepted(Stage::Hello, self.command(Stage::Hello, &hello).await?)?;
            self.capabilities = Capabilities::default();
            return Ok(());
        }

        let reply = accepted(Stage::Hello, reply)?;
        self.capabilities = Capabilities::parse(reply.lines().skip(1));
        Ok(())
    }

    async fn upgrade(&mut self, trust: &TrustStore) -> Result<(), ClientError> {
        if !self.capabilities.start_tls {
            return self.go_on_without_tls(ClientErrorKind::StartTlsNotOffered);
        }

        self.tls.was_offered = true;
        let reply = self.command(Stage::StartTls, "STARTTLS").await?;
        if !reply.is_positive_completion() {
            return self.go_on_without_tls(ClientErrorKind::StartTlsRefused(reply));
        }

        if self.channel.has_unread() {
            return Err(ClientError::new(Stage::StartTls, ClientErrorKind::DataBeforeHandshake));
        }

        self.encrypt(trust).await?;
        self.say_hello().await
    }

    fn go_on_without_tls(&mut self, reason: ClientErrorKind) -> Result<(), ClientError> {
        match self.target.tls.tls {
            TlsUse::Required => Err(ClientError::new(Stage::StartTls, reason)),
            TlsUse::Opportunistic | TlsUse::Disabled => {
                self.tls.fell_back_to_plaintext = true;
                Ok(())
            }
        }
    }

    async fn encrypt(&mut self, trust: &TrustStore) -> Result<(), ClientError> {
        let verifier = PeerVerifier::new(self.target.tls.clone(), trust.clone(), Arc::clone(&self.clock));
        let server_name = &self.target.tls.server_name;
        let handshake = self.channel.start_tls(&verifier, server_name, self.options.tls_handshake_timeout).await;
        let peer = verifier.report();
        match handshake {
            Ok(negotiated) => {
                metrics::TLS_HANDSHAKES.add(1);
                self.tls.negotiated = Some(negotiated);
                self.tls.peer = peer;
                Ok(())
            }
            Err(source) => {
                metrics::TLS_FAILURES.add(1);
                let kind = ClientErrorKind::HandshakeFailed { source, peer: peer.map(Box::new) };
                Err(ClientError::new(Stage::StartTls, kind))
            }
        }
    }

    async fn authenticate(&mut self, credentials: Credentials) -> Result<(), ClientError> {
        if !self.tls.is_encrypted() && self.target.tls.tls != TlsUse::Disabled {
            return Err(ClientError::new(Stage::Authentication, ClientErrorKind::CredentialsNeedTls));
        }

        let offers = |mechanism: &str| self.capabilities.auth_mechanisms.iter().any(|offered| offered == mechanism);
        let reply = if offers("PLAIN") {
            let credentials = PlainCredentials {
                authorization_id: String::new(),
                user_name: credentials.user_name,
                password: credentials.password,
            };
            let line = format!("AUTH PLAIN {}", credentials.initial_response());
            self.command(Stage::Authentication, &line).await?
        } else if offers("LOGIN") {
            self.log_in(&credentials).await?
        } else {
            NO_KNOWN_MECHANISM
        };
        accepted(Stage::Authentication, reply)?;
        self.say_hello().await
    }

    async fn log_in(&mut self, credentials: &Credentials) -> Result<Reply, ClientError> {
        let mut reply = self.command(Stage::Authentication, "AUTH LOGIN").await?;
        for answer in [&credentials.user_name, &credentials.password] {
            if reply.code() != MORE_CREDENTIALS_WANTED {
                break;
            }

            reply = self.command(Stage::Authentication, &encode_base64(answer)).await?;
        }

        Ok(reply)
    }
}

async fn open(target: &Target) -> io::Result<TcpStream> {
    let socket = if target.address.is_ipv4() { TcpSocket::new_v4()? } else { TcpSocket::new_v6()? };
    if let Some(local_address) = target.local_address {
        socket.bind((local_address, 0).into())?;
    }

    let stream = socket.connect(target.address).await?;
    stream.set_nodelay(true)?;
    Ok(stream)
}

fn accepted(stage: Stage, reply: Reply) -> Result<Reply, ClientError> {
    if reply.is_positive_completion() {
        Ok(reply)
    } else {
        Err(ClientError::new(stage, ClientErrorKind::Refused(reply)))
    }
}
