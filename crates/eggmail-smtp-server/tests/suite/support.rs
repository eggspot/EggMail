use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::{Clock, EmailAddress, NullLog, SystemClock};
use eggmail_smtp_protocol::{MailParameters, PlainCredentials, RcptParameters, Reply, replies};
use eggmail_smtp_server::{
    Envelope, ListenerMode, ListenerOptions, ListenerRole, MemoryReservation, Message, MessageSizeLimit,
    ServerOptions, Session, SessionHandler, SmtpServer, SmtpService, StartError,
};
use eggmail_testkit::{LocalhostTls, RawSmtpClient};

pub(crate) const HOST_NAME: &str = "mx.test";

#[derive(Debug, Clone)]
pub(crate) struct ReceivedMessage {
    pub(crate) sender: String,
    pub(crate) recipients: Vec<String>,
    pub(crate) parameters: MailParameters,
    pub(crate) body: String,
    pub(crate) received_header: String,
    pub(crate) user: Option<String>,
    pub(crate) is_encrypted: bool,
}

#[derive(Default)]
pub(crate) struct Records {
    messages: Mutex<Vec<ReceivedMessage>>,
    refusals: Mutex<Vec<Reply>>,
    reservations: Mutex<Vec<bool>>,
    pub(crate) sender_checks: AtomicUsize,
    pub(crate) recipient_checks: AtomicUsize,
    pub(crate) auth_attempts: AtomicUsize,
    pub(crate) message_starts: AtomicUsize,
    pub(crate) ended_sessions: AtomicUsize,
}

fn copy_of<T: Clone>(values: &Mutex<Vec<T>>) -> Vec<T> {
    values.lock().unwrap_or_else(PoisonError::into_inner).clone()
}

fn add<T>(values: &Mutex<Vec<T>>, value: T) {
    values.lock().unwrap_or_else(PoisonError::into_inner).push(value);
}

impl Records {
    pub(crate) fn messages(&self) -> Vec<ReceivedMessage> {
        copy_of(&self.messages)
    }

    pub(crate) fn bodies(&self) -> Vec<String> {
        self.messages().into_iter().map(|message| message.body).collect()
    }

    pub(crate) fn only_message(&self) -> ReceivedMessage {
        let mut messages = self.messages();
        assert_eq!(messages.len(), 1);
        messages.remove(0)
    }

    pub(crate) fn refusals(&self) -> Vec<u16> {
        copy_of(&self.refusals).iter().map(Reply::code).collect()
    }

    pub(crate) fn reservations(&self) -> Vec<bool> {
        copy_of(&self.reservations)
    }
}

pub(crate) fn count(counter: &AtomicUsize) -> usize {
    counter.load(Ordering::SeqCst)
}

fn increment(counter: &AtomicUsize) {
    counter.fetch_add(1, Ordering::SeqCst);
}

#[derive(Default, Clone)]
pub(crate) struct Behaviour {
    pub(crate) connection_refusal: Option<Reply>,
    pub(crate) start_refusal: Option<Reply>,
    pub(crate) final_reply: Option<Reply>,
    pub(crate) bytes_reserved_per_recipient: Option<u64>,
    pub(crate) panics_on_message: bool,
    pub(crate) never_finishes_a_message: bool,
}

struct TestService {
    behaviour: Behaviour,
    records: Arc<Records>,
}

struct TestHandler {
    behaviour: Behaviour,
    records: Arc<Records>,
    size_limit: MessageSizeLimit,
    reservations: Vec<MemoryReservation>,
}

impl SmtpService for TestService {
    type Handler = TestHandler;

    async fn connect(&self, _session: &Session) -> Result<TestHandler, Reply> {
        match &self.behaviour.connection_refusal {
            Some(refusal) => Err(refusal.clone()),
            None => Ok(TestHandler {
                behaviour: self.behaviour.clone(),
                records: Arc::clone(&self.records),
                size_limit: None,
                reservations: Vec::new(),
            }),
        }
    }
}

impl SessionHandler for TestHandler {
    async fn authenticate(&mut self, _session: &Session, credentials: PlainCredentials) -> Result<String, Reply> {
        increment(&self.records.auth_attempts);
        if (credentials.user_name.as_str(), credentials.password.as_str()) == ("user", "pass") {
            Ok(credentials.user_name)
        } else {
            Err(replies::AUTH_FAILED)
        }
    }

    async fn check_sender(&mut self, _session: &Session, _envelope: &Envelope) -> Result<(), Reply> {
        increment(&self.records.sender_checks);
        self.size_limit = None;
        self.reservations.clear();
        Ok(())
    }

    async fn check_recipient(
        &mut self,
        session: &Session,
        _envelope: &Envelope,
        recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        increment(&self.records.recipient_checks);
        if let Some(bytes) = self.behaviour.bytes_reserved_per_recipient {
            let reservation = session.reserve_memory(bytes);
            add(&self.records.reservations, reservation.is_some());
            self.reservations.extend(reservation);
        }

        match recipient.local_part() {
            "reject" => return Err(Reply::new(550, Some("5.1.1"), "No such user")),
            "small" => self.size_limit = Some(100),
            _ => {}
        }

        Ok(())
    }

    async fn start_message(
        &mut self,
        _session: &Session,
        _envelope: &Envelope,
    ) -> Result<MessageSizeLimit, Reply> {
        increment(&self.records.message_starts);
        match &self.behaviour.start_refusal {
            Some(refusal) => Err(refusal.clone()),
            None => Ok(self.size_limit),
        }
    }

    async fn receive(&mut self, session: &Session, message: Message) -> Reply {
        assert!(!self.behaviour.panics_on_message, "the handler was told to fail");
        if self.behaviour.never_finishes_a_message {
            std::future::pending::<()>().await;
        }

        if let Some(reply) = &self.behaviour.final_reply {
            return reply.clone();
        }

        let received = ReceivedMessage {
            sender: message.envelope.sender.to_string(),
            recipients: message.envelope.recipients.iter().map(ToString::to_string).collect(),
            parameters: message.envelope.parameters.clone(),
            body: String::from_utf8(message.body.to_vec()).expect("a UTF-8 body"),
            received_header: String::from_utf8(message.received_header.clone()).expect("a UTF-8 header"),
            user: session.user.clone(),
            is_encrypted: session.tls.is_some(),
        };
        add(&self.records.messages, received);
        Reply::new(250, Some("2.0.0"), "Queued as TEST")
    }

    fn message_refused(&mut self, _session: &Session, reply: &Reply) {
        add(&self.records.refusals, reply.clone());
    }
}

impl Drop for TestHandler {
    fn drop(&mut self) {
        increment(&self.records.ended_sessions);
    }
}

pub(crate) struct TestServer {
    pub(crate) server: SmtpServer,
    pub(crate) records: Arc<Records>,
}

pub(crate) fn local_listener(name: &str, mode: ListenerMode, role: ListenerRole) -> ListenerOptions {
    ListenerOptions { address: IpAddr::V4(Ipv4Addr::LOCALHOST), ..ListenerOptions::new(name, 0, mode, role) }
}

pub(crate) fn default_options() -> ServerOptions {
    ServerOptions {
        host_name: HOST_NAME.to_owned(),
        certificates: Some(LocalhostTls::shared().server_certificates()),
        auth_failure_delay: Duration::ZERO,
        listeners: vec![
            local_listener("open", ListenerMode::Plain, ListenerRole::Bounce),
            local_listener("submission", ListenerMode::StartTls, ListenerRole::Submission),
            local_listener("smtps", ListenerMode::Implicit, ListenerRole::Submission),
        ],
        ..ServerOptions::default()
    }
}

impl TestServer {
    pub(crate) fn start() -> Self {
        Self::with_options(|_| {})
    }

    pub(crate) fn with_options(change: impl FnOnce(&mut ServerOptions)) -> Self {
        Self::with(Behaviour::default(), Arc::new(SystemClock), change)
    }

    pub(crate) fn with_behaviour(behaviour: Behaviour) -> Self {
        Self::with(behaviour, Arc::new(SystemClock), |_| {})
    }

    pub(crate) fn with(
        behaviour: Behaviour,
        clock: Arc<dyn Clock>,
        change: impl FnOnce(&mut ServerOptions),
    ) -> Self {
        let mut options = default_options();
        change(&mut options);
        Self::try_start(options, behaviour, clock).expect("a running server")
    }

    pub(crate) fn try_start(
        options: ServerOptions,
        behaviour: Behaviour,
        clock: Arc<dyn Clock>,
    ) -> Result<Self, StartError> {
        let records = Arc::new(Records::default());
        let service = TestService { behaviour, records: Arc::clone(&records) };
        let server = SmtpServer::start(options, service, clock, Arc::new(NullLog))?;
        Ok(Self { server, records })
    }

    pub(crate) async fn connect(&self, listener: &str) -> RawSmtpClient {
        RawSmtpClient::connect(self.server.address_of(listener).expect("a listener of this name")).await
    }

    pub(crate) async fn greeted(&self, listener: &str) -> RawSmtpClient {
        let mut client = self.connect(listener).await;
        client.expect(220).await;
        client.ehlo().await;
        client
    }

    pub(crate) async fn encrypted(&self) -> RawSmtpClient {
        let mut client = self.connect("smtps").await;
        client.start_tls().await.expect("a TLS connection");
        client.expect(220).await;
        client.ehlo().await;
        client
    }
}

pub(crate) async fn eventually(description: &str, mut is_met: impl FnMut() -> bool) {
    for _ in 0..1000 {
        if is_met() {
            return;
        }

        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    panic!("still not: {description}");
}
