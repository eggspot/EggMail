use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::{EmailAddress, NullLog, SystemClock};
use eggmail_smtp_client::{
    ClientError, ClientOptions, ConnectionPool, Credentials, Envelope, PoolLimits, SmtpConnection, Target, TlsStart,
};
use eggmail_smtp_protocol::{MailParameters, PlainCredentials, RcptParameters, Reply, replies};
use eggmail_smtp_server::{
    Envelope as ReceivedEnvelope, ListenerMode, ListenerOptions, ListenerRole, Message, ServerOptions, Session,
    SessionHandler, SmtpServer, SmtpService,
};
use eggmail_testkit::LocalhostTls;
use eggmail_tls::{TlsRequirements, TrustStore};

pub(crate) const HOST: &str = "localhost";

#[derive(Debug, Clone)]
pub(crate) struct ReceivedMessage {
    pub(crate) sender: String,
    pub(crate) recipients: Vec<String>,
    pub(crate) parameters: MailParameters,
    pub(crate) body: String,
}

#[derive(Default)]
struct State {
    messages: Mutex<Vec<ReceivedMessage>>,
    final_reply: Mutex<Option<Reply>>,
    connection_count: AtomicUsize,
}

struct Service(Arc<State>);

impl SmtpService for Service {
    type Handler = Handler;

    async fn connect(&self, _session: &Session) -> Result<Handler, Reply> {
        self.0.connection_count.fetch_add(1, Ordering::SeqCst);
        Ok(Handler(Arc::clone(&self.0)))
    }
}

struct Handler(Arc<State>);

impl SessionHandler for Handler {
    async fn authenticate(&mut self, _session: &Session, credentials: PlainCredentials) -> Result<String, Reply> {
        if (credentials.user_name.as_str(), credentials.password.as_str()) == ("relay", "secret") {
            Ok(credentials.user_name)
        } else {
            Err(replies::AUTH_FAILED)
        }
    }

    async fn check_sender(&mut self, _session: &Session, _envelope: &ReceivedEnvelope) -> Result<(), Reply> {
        Ok(())
    }

    async fn check_recipient(
        &mut self,
        _session: &Session,
        _envelope: &ReceivedEnvelope,
        recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        if recipient.local_part().starts_with("bad") {
            return Err(Reply::new(550, Some("5.1.1"), "No such user"));
        }

        Ok(())
    }

    async fn receive(&mut self, _session: &Session, message: Message) -> Reply {
        let received = ReceivedMessage {
            sender: message.envelope.sender.to_string(),
            recipients: message.envelope.recipients.iter().map(ToString::to_string).collect(),
            parameters: message.envelope.parameters.clone(),
            body: String::from_utf8(message.body.to_vec()).expect("a UTF-8 body"),
        };
        self.0.messages.lock().unwrap_or_else(PoisonError::into_inner).push(received);
        let final_reply = self.0.final_reply.lock().unwrap_or_else(PoisonError::into_inner).clone();
        final_reply.unwrap_or(Reply::new(250, Some("2.0.0"), "Queued"))
    }
}

pub(crate) struct Receiver {
    server: SmtpServer,
    state: Arc<State>,
}

impl Receiver {
    pub(crate) fn start() -> Self {
        Self::with_options(|_| {})
    }

    pub(crate) fn with_options(change: impl FnOnce(&mut ServerOptions)) -> Self {
        let listener = |name, mode, role| ListenerOptions {
            address: IpAddr::V4(Ipv4Addr::LOCALHOST),
            ..ListenerOptions::new(name, 0, mode, role)
        };
        let mut options = ServerOptions {
            host_name: "mx.remote.test".to_owned(),
            certificates: Some(LocalhostTls::shared().server_certificates()),
            auth_failure_delay: Duration::ZERO,
            listeners: vec![
                listener("mx", ListenerMode::StartTls, ListenerRole::Bounce),
                listener("smtps", ListenerMode::Implicit, ListenerRole::Submission),
            ],
            ..ServerOptions::default()
        };
        change(&mut options);
        let state = Arc::new(State::default());
        let service = Service(Arc::clone(&state));
        let server = SmtpServer::start(options, service, Arc::new(SystemClock), Arc::new(NullLog))
            .expect("a running server");
        Self { server, state }
    }

    pub(crate) fn target(&self, tls: TlsRequirements) -> Target {
        Target::new(self.server.address_of("mx").expect("the mx listener"), tls)
    }

    pub(crate) fn plain_target(&self) -> Target {
        self.target(TlsRequirements::disabled(HOST))
    }

    pub(crate) fn relay_target(&self, password: &str) -> Target {
        let credentials = Credentials { user_name: "relay".to_owned(), password: password.to_owned() };
        Target {
            address: self.server.address_of("smtps").expect("the smtps listener"),
            tls_start: TlsStart::Immediately,
            credentials: Some(credentials),
            ..self.target(TlsRequirements::verified(HOST))
        }
    }

    pub(crate) fn messages(&self) -> Vec<ReceivedMessage> {
        self.state.messages.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    pub(crate) fn only_message(&self) -> ReceivedMessage {
        let mut messages = self.messages();
        assert_eq!(messages.len(), 1);
        messages.remove(0)
    }

    pub(crate) fn connection_count(&self) -> usize {
        self.state.connection_count.load(Ordering::SeqCst)
    }

    pub(crate) fn answer_messages_with(&self, reply: Reply) {
        *self.state.final_reply.lock().unwrap_or_else(PoisonError::into_inner) = Some(reply);
    }
}

pub(crate) fn options() -> ClientOptions {
    let limit = Duration::from_secs(30);
    ClientOptions {
        host_name: "client.test".to_owned(),
        greeting_timeout: limit,
        command_timeout: limit,
        data_start_timeout: limit,
        data_block_timeout: limit,
        end_of_data_timeout: limit,
        ..ClientOptions::default()
    }
}

pub(crate) fn trust() -> TrustStore {
    TrustStore::trusting([LocalhostTls::shared().authority.encoded.as_slice()])
}

pub(crate) async fn connect(target: Target, options: ClientOptions) -> Result<SmtpConnection, ClientError> {
    SmtpConnection::connect(target, Arc::new(options), &trust(), Arc::new(SystemClock)).await
}

pub(crate) async fn connected(target: Target) -> SmtpConnection {
    connect(target, options()).await.expect("a connection")
}

pub(crate) async fn refused(target: Target) -> ClientError {
    connect(target, options()).await.err().expect("no connection")
}

pub(crate) fn plain(address: SocketAddr) -> Target {
    Target::new(address, TlsRequirements::disabled("scripted.test"))
}

pub(crate) fn start_pool(limits: PoolLimits) -> Arc<ConnectionPool> {
    ConnectionPool::start(options(), limits, trust(), Arc::new(SystemClock))
}

pub(crate) fn address(text: &str) -> EmailAddress {
    EmailAddress::parse(text, true).expect("an address")
}

pub(crate) fn envelope_to(recipients: &[&str]) -> Envelope {
    Envelope {
        sender: address("sender@example.org"),
        recipients: recipients.iter().map(|recipient| address(recipient)).collect(),
        needs_smtp_utf8: false,
        has_eight_bit_content: false,
    }
}

pub(crate) fn message(body: &str) -> String {
    format!("From: a@b.example\r\nTo: c@d.example\r\nSubject: t\r\n\r\n{body}")
}
