mod authentication;
mod body;
mod content;

use std::mem;
use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::{EmailAddress, LogLevel, MemoryShare, ServerPhase as Phase, ids};
use eggmail_smtp_protocol::{
    BodyType, Capabilities, Command, CommandError, CommandOptions, MailParameters, RcptParameters, Reply, SessionRules,
    SessionState, replies,
};
use tokio::net::TcpStream;
use tokio::sync::watch;

use crate::connection::{Connection, End, unless_stopping};
use crate::metrics;
use crate::options::{ListenerMode, ListenerRole};
use crate::server::{Listener, Shared};
use crate::service::{Envelope, Session, SessionHandler, SmtpService};

const LOG_SOURCE: &str = "smtp.server";
const HELP_TEXT: &str = "https://github.com/eggspot/EggMail";
const BODY_TYPE_NOT_SUPPORTED: Reply = Reply::fixed(555, Some("5.5.4"), "BODY type not supported");
const NOT_ACCEPTING_MAIL: Reply = Reply::fixed(421, Some("4.3.2"), "Service not available, closing connection");
const TOO_MANY_MESSAGES: Reply =
    Reply::fixed(421, Some("4.7.0"), "Too many messages in this session, closing connection");
const SESSION_TOO_OLD: Reply = Reply::fixed(421, Some("4.4.2"), "Session time limit reached, closing connection");

pub(crate) enum Halt {
    End(End),
    Refused(Reply),
}

impl From<End> for Halt {
    fn from(end: End) -> Self {
        Self::End(end)
    }
}

pub(crate) async fn converse<S: SmtpService>(
    shared: Arc<Shared<S>>,
    listener: Arc<Listener>,
    stream: TcpStream,
    remote: SocketAddr,
    mut phase: watch::Receiver<Phase>,
) {
    metrics::CONNECTIONS.add(1);
    let _active = metrics::ACTIVE_SESSIONS.raised();
    let Ok(local) = stream.local_addr() else {
        return;
    };
    let mut session = new_session(&shared, &listener, canonical(remote), canonical(local));
    let mut connection = Connection::new(stream, shared.options.command_timeout, phase.clone());
    if listener.options.mode == ListenerMode::Implicit && !encrypt(&shared, &mut connection, &mut session).await {
        return;
    }

    match admit(&shared, &session, &mut phase).await {
        Ok(handler) => Conversation::new(&shared, &listener, &mut connection, session, handler, phase).run().await,
        Err(end) => {
            metrics::REFUSED_CONNECTIONS.add(1);
            if let Some(refusal) = end.reply() {
                connection.say(&refusal, false);
            }
        }
    }

    connection.close().await;
}

fn canonical(address: SocketAddr) -> SocketAddr {
    SocketAddr::new(address.ip().to_canonical(), address.port())
}

fn new_session<S>(shared: &Shared<S>, listener: &Listener, remote: SocketAddr, local: SocketAddr) -> Session {
    Session {
        id: ids::new_id(),
        remote,
        local,
        listener: listener.options.name.clone(),
        role: listener.options.role,
        connected_at: shared.clock.now(),
        client_name: None,
        tls: None,
        user: None,
        memory: memory_share(shared, listener, remote.ip()),
    }
}

fn memory_share<S>(shared: &Shared<S>, listener: &Listener, client: IpAddr) -> MemoryShare {
    MemoryShare::new(Arc::clone(&shared.memory), listener.memory.clone(), listener.network_memory.clone(), client)
}

async fn encrypt<S>(shared: &Shared<S>, connection: &mut Connection, session: &mut Session) -> bool {
    session.tls = match &shared.tls {
        Some(acceptor) => connection.start_tls(acceptor, shared.options.tls_handshake_timeout).await,
        None => None,
    };
    let is_encrypted = session.tls.is_some();
    if is_encrypted {
        metrics::TLS_HANDSHAKES.add(1);
    } else {
        metrics::TLS_FAILURES.add(1);
        let message = format!("session {} from {}: TLS handshake failed", session.id, session.remote);
        shared.log.write(LogLevel::Debug, LOG_SOURCE, &message, None);
    }

    is_encrypted
}

async fn admit<S: SmtpService>(
    shared: &Shared<S>,
    session: &Session,
    phase: &mut watch::Receiver<Phase>,
) -> Result<S::Handler, End> {
    if !shared.is_accepting_mail() {
        let text = format!("{} service not available, try again later", shared.options.host_name);
        return Err(End::Saying(Reply::new(421, Some("4.3.2"), text)));
    }

    unless_stopping(phase, shared.service.connect(session)).await?.map_err(End::Saying)
}

struct Conversation<'a, S: SmtpService> {
    shared: &'a Shared<S>,
    listener: &'a Listener,
    connection: &'a mut Connection,
    session: Session,
    handler: S::Handler,
    phase: watch::Receiver<Phase>,
    state: SessionState,
    envelope: Envelope,
    error_count: usize,
    message_count: usize,
    started_at: Duration,
    has_heard_from_client: bool,
}

impl<'a, S: SmtpService> Conversation<'a, S> {
    fn new(
        shared: &'a Shared<S>,
        listener: &'a Listener,
        connection: &'a mut Connection,
        session: Session,
        handler: S::Handler,
        phase: watch::Receiver<Phase>,
    ) -> Self {
        let options = &listener.options;
        let offers_start_tls = options.mode == ListenerMode::StartTls;
        let rules = SessionRules {
            offers_start_tls,
            offers_auth: options.role == ListenerRole::Submission,
            allows_insecure_auth: options.allows_insecure_auth,
            mail_requires_tls: options.requires_auth && offers_start_tls && !options.allows_insecure_auth,
            mail_requires_auth: options.requires_auth,
            max_recipients: options.max_recipients.unwrap_or(shared.options.max_recipients),
        };
        Self {
            state: SessionState::new(rules, session.tls.is_some()),
            shared,
            listener,
            connection,
            session,
            handler,
            phase,
            envelope: Envelope::empty(),
            error_count: 0,
            message_count: 0,
            started_at: shared.clock.monotonic(),
            has_heard_from_client: false,
        }
    }

    async fn run(mut self) {
        let options = &self.shared.options;
        self.say(&replies::greeting(&options.host_name, &options.product_name));
        let end = loop {
            if let Err(end) = self.exchange().await {
                break end;
            }
        };
        self.log_violation(&end);
        if let Some(farewell) = end.reply() {
            self.say(&farewell);
        }
    }

    fn log_violation(&self, end: &End) {
        let violation = match end {
            End::Disconnected | End::Saying(_) => return,
            End::BrokenLine(error) => format!("{error:?} in a command line"),
            End::BrokenContent(violation) => format!("{violation} in message data (possible smuggling attempt)"),
        };
        metrics::PROTOCOL_ERRORS.add(1);
        let message = format!("session {} from {}: {violation}", self.session.id, self.session.remote);
        self.shared.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
    }

    fn say(&mut self, reply: &Reply) {
        let includes_enhanced_code = self.shared.options.offers_enhanced_status_codes && self.state.used_ehlo();
        self.connection.say(reply, includes_enhanced_code);
    }

    fn refuse(&mut self, reply: &Reply) -> Result<(), End> {
        metrics::PROTOCOL_ERRORS.add(1);
        self.say(reply);
        self.error_count += 1;
        if self.error_count >= self.shared.options.max_errors_per_session {
            return Err(End::Saying(replies::TOO_MANY_ERRORS));
        }

        Ok(())
    }

    async fn exchange(&mut self) -> Result<(), End> {
        match self.next_command().await? {
            Ok(command) => self.obey(command).await,
            Err(error @ CommandError::UnknownChunkSize) => Err(End::Saying(error.reply())),
            Err(error) => self.refuse(&error.reply()),
        }
    }

    async fn next_command(&mut self) -> Result<Result<Command, CommandError>, End> {
        let options = &self.shared.options;
        let age = self.shared.clock.elapsed_since(self.started_at);
        if self.listener.options.max_session_duration.is_some_and(|limit| age > limit) {
            return Err(End::Saying(SESSION_TOO_OLD));
        }

        let time_limit = if self.has_heard_from_client { options.command_timeout } else { options.greeting_timeout };
        let line = self.connection.read_line(options.max_line_length, time_limit).await?;
        self.has_heard_from_client = true;
        metrics::COMMANDS.add(1);
        let command_options =
            CommandOptions { max_line_length: options.max_line_length, allows_smtp_utf8: options.offers_smtp_utf8 };
        Ok(Command::parse(&line, &command_options))
    }

    async fn obey(&mut self, command: Command) -> Result<(), End> {
        if matches!(command, Command::Mail { .. }) && !self.shared.is_accepting_mail() {
            return Err(End::Saying(NOT_ACCEPTING_MAIL));
        }

        if let Err(refusal) = self.state.check(command.verb()) {
            if let Command::Bdat(chunk) = command {
                self.discard(chunk).await?;
            }

            return self.refuse(&refusal);
        }

        match command {
            Command::Helo { client_name } => self.greet(client_name, false),
            Command::Ehlo { client_name } => self.greet(client_name, true),
            Command::Noop => self.say(&replies::OK),
            Command::Rset => {
                self.end_transaction();
                self.say(&replies::RESET_OK);
            }
            Command::Vrfy => self.say(&replies::VERIFY_DISABLED),
            Command::Expn => self.say(&replies::NOT_IMPLEMENTED),
            Command::Help => self.say(&Reply::new(214, Some("2.0.0"), HELP_TEXT)),
            Command::Quit => return Err(End::Saying(replies::BYE)),
            Command::StartTls => return self.start_tls().await,
            Command::Auth { mechanism, initial_response } => {
                return self.authenticate(&mechanism, initial_response).await;
            }
            Command::Mail { sender, parameters } => return self.begin_transaction(sender, parameters).await,
            Command::Rcpt { recipient, parameters } => return self.add_recipient(recipient, &parameters).await,
            Command::Data => return self.receive_data().await,
            Command::Bdat(chunk) => return self.receive_chunks(chunk).await,
        }

        Ok(())
    }

    fn greet(&mut self, client_name: String, is_ehlo: bool) {
        self.end_transaction();
        self.state.greet(is_ehlo);
        let greeting = format!("{} greets {client_name}", self.shared.options.host_name);
        self.session.client_name = Some(client_name);
        let reply = if is_ehlo {
            Reply::with_lines(250, None, self.capabilities().ehlo_lines(greeting))
        } else {
            Reply::new(250, None, greeting)
        };
        self.say(&reply);
    }

    fn capabilities(&self) -> Capabilities {
        let options = &self.shared.options;
        let mechanisms: &[&str] = if self.state.may_authenticate() { &["PLAIN", "LOGIN"] } else { &[] };
        Capabilities {
            pipelining: options.offers_pipelining,
            eight_bit_mime: options.offers_eight_bit_mime,
            smtp_utf8: options.offers_smtp_utf8,
            chunking: options.offers_chunking,
            enhanced_status_codes: options.offers_enhanced_status_codes,
            start_tls: self.state.rules().offers_start_tls && !self.state.is_encrypted(),
            max_message_size: Some(self.max_message_size()),
            auth_mechanisms: mechanisms.iter().map(|mechanism| (*mechanism).to_owned()).collect(),
            ..Capabilities::default()
        }
    }

    fn max_message_size(&self) -> u64 {
        self.listener.options.max_message_size.unwrap_or(self.shared.options.max_message_size)
    }

    async fn start_tls(&mut self) -> Result<(), End> {
        if !self.connection.unread().is_empty() {
            return Err(End::Disconnected);
        }

        self.say(&replies::READY_FOR_TLS);
        self.connection.flush().await?;
        if !encrypt(self.shared, self.connection, &mut self.session).await {
            return Err(End::Disconnected);
        }

        self.end_transaction();
        self.state.start_over_encrypted();
        self.session.client_name = None;
        Ok(())
    }

    async fn begin_transaction(&mut self, sender: EmailAddress, parameters: MailParameters) -> Result<(), End> {
        if parameters.size.is_some_and(|size| size > self.max_message_size()) {
            return self.refuse(&replies::MESSAGE_TOO_LARGE);
        }

        let is_supported = match parameters.body_type {
            BodyType::SevenBit => true,
            BodyType::EightBitMime => self.shared.options.offers_eight_bit_mime,
            BodyType::BinaryMime => false,
        };
        if !is_supported {
            return self.refuse(&BODY_TYPE_NOT_SUPPORTED);
        }

        if self.message_count >= self.shared.options.max_messages_per_session {
            return Err(End::Saying(TOO_MANY_MESSAGES));
        }

        let envelope = Envelope { sender, parameters, recipients: Vec::new() };
        let check = self.handler.check_sender(&self.session, &envelope);
        if let Err(refusal) = unless_stopping(&mut self.phase, check).await? {
            return self.refuse(&refusal);
        }

        self.envelope = envelope;
        self.state.begin_transaction();
        self.say(&replies::SENDER_OK);
        Ok(())
    }

    async fn add_recipient(&mut self, recipient: EmailAddress, parameters: &RcptParameters) -> Result<(), End> {
        let check = self.handler.check_recipient(&self.session, &self.envelope, &recipient, parameters);
        if let Err(refusal) = unless_stopping(&mut self.phase, check).await? {
            return self.refuse(&refusal);
        }

        self.envelope.recipients.push(recipient);
        self.state.add_recipient();
        self.say(&replies::RECIPIENT_OK);
        Ok(())
    }

    fn end_transaction(&mut self) -> Envelope {
        self.state.end_transaction();
        mem::replace(&mut self.envelope, Envelope::empty())
    }
}
