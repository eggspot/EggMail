use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::{EmailAddress, NullLog, SystemClock};
use eggmail_smtp_protocol::{MailParameters, PlainCredentials, RcptParameters, Reply, replies};
use eggmail_smtp_server::{
    Envelope, ListenerMode, ListenerOptions, ListenerRole, Message, MessageSizeLimit, ServerOptions, Session,
    SessionHandler, SmtpServer, SmtpService,
};
use tokio::sync::watch;

use crate::localhost_tls::LocalhostTls;

pub const RELAY_USER: &str = "relay-user";
pub(crate) const ACCEPTED: &str = "Accepted by the remote server";

type RecipientAnswer = Arc<dyn Fn(&str) -> Option<Reply> + Send + Sync>;
type MessageAnswer = Arc<dyn Fn(&ReceivedMessage) -> Option<Reply> + Send + Sync>;
type AnswerDelay = Arc<dyn Fn(&ReceivedMessage) -> Duration + Send + Sync>;

#[derive(Debug, Clone)]
pub struct ReceivedMessage {
    pub sender: String,
    pub recipients: Vec<String>,
    pub parameters: MailParameters,
    pub body: Vec<u8>,
    pub is_encrypted: bool,
}

impl ReceivedMessage {
    pub fn text(&self) -> String {
        String::from_utf8(self.body.clone()).expect("a UTF-8 message")
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Passage {
    #[default]
    Open,
    Closed,
    Reached,
}

#[derive(Default)]
pub struct Gate {
    passage: watch::Sender<Passage>,
}

impl Gate {
    pub fn close(&self) {
        self.passage.send_replace(Passage::Closed);
    }

    pub fn open(&self) {
        self.passage.send_replace(Passage::Open);
    }

    pub async fn reached(&self) {
        let arrival = async {
            let mut passage = self.passage.subscribe();
            passage.wait_for(|passage| *passage == Passage::Reached).await.expect("a gate in use");
        };
        tokio::time::timeout(Duration::from_secs(30), arrival).await.expect("the gate is reached in time");
    }

    pub(crate) async fn pass(&self) {
        let mut passage = self.passage.subscribe();
        self.passage.send_if_modified(|passage| {
            let is_first = *passage == Passage::Closed;
            if is_first {
                *passage = Passage::Reached;
            }

            is_first
        });
        passage.wait_for(|passage| *passage == Passage::Open).await.expect("a gate in use");
    }
}

#[derive(Default)]
struct Behaviour {
    recipient_answer: Option<RecipientAnswer>,
    message_answer: Option<MessageAnswer>,
    answer_delay: Option<AnswerDelay>,
    password: Option<String>,
}

#[derive(Default)]
struct Shared {
    behaviour: Mutex<Behaviour>,
    messages: Mutex<Vec<ReceivedMessage>>,
    connections: AtomicUsize,
    offered_messages: AtomicUsize,
    recipient_gate: Gate,
    message_gate: Gate,
}

impl Shared {
    fn behaviour(&self) -> MutexGuard<'_, Behaviour> {
        self.behaviour.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn messages(&self) -> MutexGuard<'_, Vec<ReceivedMessage>> {
        self.messages.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[derive(Clone)]
struct RecordingService(Arc<Shared>);

impl SmtpService for RecordingService {
    type Handler = Self;

    async fn connect(&self, _session: &Session) -> Result<Self, Reply> {
        self.0.connections.fetch_add(1, Ordering::SeqCst);
        Ok(self.clone())
    }
}

impl SessionHandler for RecordingService {
    async fn authenticate(&mut self, _session: &Session, credentials: PlainCredentials) -> Result<String, Reply> {
        let is_known = credentials.user_name == RELAY_USER
            && self.0.behaviour().password.as_deref() == Some(credentials.password.as_str());
        if is_known { Ok(credentials.user_name) } else { Err(replies::AUTH_FAILED) }
    }

    async fn check_sender(&mut self, _session: &Session, _envelope: &Envelope) -> Result<(), Reply> {
        Ok(())
    }

    async fn check_recipient(
        &mut self,
        _session: &Session,
        _envelope: &Envelope,
        recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        self.0.recipient_gate.pass().await;
        let answer = self.0.behaviour().recipient_answer.clone();
        answer.and_then(|answer| answer(recipient.as_str())).map_or(Ok(()), Err)
    }

    async fn start_message(&mut self, _session: &Session, _envelope: &Envelope) -> Result<MessageSizeLimit, Reply> {
        Ok(None)
    }

    async fn receive(&mut self, session: &Session, message: Message) -> Reply {
        self.0.offered_messages.fetch_add(1, Ordering::SeqCst);
        self.0.message_gate.pass().await;
        let Envelope { sender, recipients, parameters } = &message.envelope;
        let message = ReceivedMessage {
            sender: sender.as_str().to_owned(),
            recipients: recipients.iter().map(|recipient| recipient.as_str().to_owned()).collect(),
            parameters: parameters.clone(),
            body: message.body.to_vec(),
            is_encrypted: session.tls.is_some(),
        };
        let (answer, delay) = {
            let behaviour = self.0.behaviour();
            (behaviour.message_answer.clone(), behaviour.answer_delay.clone())
        };
        if let Some(reply) = answer.and_then(|answer| answer(&message)) {
            return reply;
        }

        let delay = delay.map_or(Duration::ZERO, |delay| delay(&message));
        self.0.messages().push(message);
        tokio::time::sleep(delay).await;
        Reply::new(250, Some("2.0.0"), ACCEPTED)
    }

    fn message_refused(&mut self, _session: &Session, _reply: &Reply) {}
}

#[derive(Debug, Clone, Copy)]
pub struct RemoteOptions {
    pub offers_smtp_utf8: bool,
    pub offers_eight_bit_mime: bool,
    pub offers_start_tls: bool,
}

impl Default for RemoteOptions {
    fn default() -> Self {
        Self { offers_smtp_utf8: true, offers_eight_bit_mime: true, offers_start_tls: false }
    }
}

pub struct RemoteServer {
    server: SmtpServer,
    shared: Arc<Shared>,
    certificate: Vec<u8>,
}

impl RemoteServer {
    pub fn start(host_name: &str, options: RemoteOptions) -> Self {
        let listener = |name, mode, role| {
            let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
            ListenerOptions { address, requires_auth: false, ..ListenerOptions::new(name, 0, mode, role) }
        };
        let mode = if options.offers_start_tls { ListenerMode::StartTls } else { ListenerMode::Plain };
        let relay = listener("relay", ListenerMode::StartTls, ListenerRole::Submission);
        let tls = LocalhostTls::for_host(host_name);
        let server_options = ServerOptions {
            host_name: host_name.to_owned(),
            offers_smtp_utf8: options.offers_smtp_utf8,
            offers_eight_bit_mime: options.offers_eight_bit_mime,
            certificates: Some(tls.server_certificates()),
            auth_failure_delay: Duration::ZERO,
            listeners: vec![
                listener("mx", mode, ListenerRole::Bounce),
                ListenerOptions { requires_auth: true, ..relay },
            ],
            ..ServerOptions::default()
        };
        let shared = Arc::new(Shared::default());
        let service = RecordingService(Arc::clone(&shared));
        let server = SmtpServer::start(server_options, service, Arc::new(SystemClock), Arc::new(NullLog));
        Self { server: server.expect("a running server"), shared, certificate: tls.certificate.encoded }
    }

    pub fn certificate(&self) -> &[u8] {
        &self.certificate
    }

    pub fn mx_port(&self) -> u16 {
        self.server.address_of("mx").expect("the MX listener").port()
    }

    pub fn relay_port(&self) -> u16 {
        self.server.address_of("relay").expect("the relay listener").port()
    }

    pub fn connections(&self) -> usize {
        self.shared.connections.load(Ordering::SeqCst)
    }

    pub fn offered_messages(&self) -> usize {
        self.shared.offered_messages.load(Ordering::SeqCst)
    }

    pub fn messages(&self) -> Vec<ReceivedMessage> {
        self.shared.messages().clone()
    }

    pub fn messages_to(&self, recipient: &str) -> Vec<ReceivedMessage> {
        let mut messages = self.messages();
        messages.retain(|message| message.recipients.iter().any(|known| known == recipient));
        messages
    }

    pub fn only_message(&self) -> ReceivedMessage {
        let mut messages = self.messages();
        assert_eq!(messages.len(), 1, "{messages:?}");
        messages.remove(0)
    }

    pub fn answer_recipients(&self, answer: impl Fn(&str) -> Option<Reply> + Send + Sync + 'static) {
        self.shared.behaviour().recipient_answer = Some(Arc::new(answer));
    }

    pub fn refuse_messages_with(&self, reply: Reply) {
        self.answer_messages(move |_| Some(reply.clone()));
    }

    pub fn answer_messages(&self, answer: impl Fn(&ReceivedMessage) -> Option<Reply> + Send + Sync + 'static) {
        self.shared.behaviour().message_answer = Some(Arc::new(answer));
    }

    pub fn delay_answers(&self, delay: impl Fn(&ReceivedMessage) -> Duration + Send + Sync + 'static) {
        self.shared.behaviour().answer_delay = Some(Arc::new(delay));
    }

    pub fn take_messages(&self) {
        self.shared.behaviour().message_answer = None;
    }

    pub fn accept_password(&self, password: &str) {
        self.shared.behaviour().password = Some(password.to_owned());
    }

    pub fn recipient_gate(&self) -> &Gate {
        &self.shared.recipient_gate
    }

    pub fn message_gate(&self) -> &Gate {
        &self.shared.message_gate
    }
}
