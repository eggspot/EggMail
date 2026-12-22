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
use eggmail_testkit::LocalhostTls;
use tokio::sync::watch;

pub(crate) const RELAY_USER: &str = "relay-user";

type RecipientAnswer = Arc<dyn Fn(&str) -> Option<Reply> + Send + Sync>;

#[derive(Debug, Clone)]
pub(crate) struct ReceivedMessage {
    pub(crate) sender: String,
    pub(crate) recipients: Vec<String>,
    pub(crate) parameters: MailParameters,
    pub(crate) body: Vec<u8>,
    pub(crate) is_encrypted: bool,
}

impl ReceivedMessage {
    pub(crate) fn text(&self) -> String {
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
pub(crate) struct Gate {
    passage: watch::Sender<Passage>,
}

impl Gate {
    pub(crate) fn close(&self) {
        self.passage.send_replace(Passage::Closed);
    }

    pub(crate) fn open(&self) {
        self.passage.send_replace(Passage::Open);
    }

    pub(crate) async fn reached(&self) {
        let arrival = async {
            let mut passage = self.passage.subscribe();
            passage.wait_for(|passage| *passage == Passage::Reached).await.expect("a gate in use");
        };
        tokio::time::timeout(Duration::from_secs(30), arrival).await.expect("the gate is reached in time");
    }

    async fn pass(&self) {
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
    final_reply: Option<Reply>,
    password: Option<String>,
}

#[derive(Default)]
struct Shared {
    behaviour: Mutex<Behaviour>,
    messages: Mutex<Vec<ReceivedMessage>>,
    connections: AtomicUsize,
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
        self.0.message_gate.pass().await;
        let final_reply = self.0.behaviour().final_reply.clone();
        if let Some(reply) = final_reply {
            return reply;
        }

        let Envelope { sender, recipients, parameters } = &message.envelope;
        self.0.messages().push(ReceivedMessage {
            sender: sender.as_str().to_owned(),
            recipients: recipients.iter().map(|recipient| recipient.as_str().to_owned()).collect(),
            parameters: parameters.clone(),
            body: message.body.to_vec(),
            is_encrypted: session.tls.is_some(),
        });
        Reply::new(250, Some("2.0.0"), "Accepted")
    }

    fn message_refused(&mut self, _session: &Session, _reply: &Reply) {}
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct RemoteOptions {
    pub(crate) offers_smtp_utf8: bool,
    pub(crate) offers_eight_bit_mime: bool,
    pub(crate) offers_start_tls: bool,
}

impl Default for RemoteOptions {
    fn default() -> Self {
        Self { offers_smtp_utf8: true, offers_eight_bit_mime: true, offers_start_tls: false }
    }
}

pub(crate) struct RemoteServer {
    server: SmtpServer,
    shared: Arc<Shared>,
}

impl RemoteServer {
    pub(crate) fn start(host_name: &str, options: RemoteOptions) -> Self {
        let listener = |name, mode, role| {
            let address = IpAddr::V4(Ipv4Addr::LOCALHOST);
            ListenerOptions { address, requires_auth: false, ..ListenerOptions::new(name, 0, mode, role) }
        };
        let mode = if options.offers_start_tls { ListenerMode::StartTls } else { ListenerMode::Plain };
        let relay = listener("relay", ListenerMode::StartTls, ListenerRole::Submission);
        let server_options = ServerOptions {
            host_name: host_name.to_owned(),
            offers_smtp_utf8: options.offers_smtp_utf8,
            offers_eight_bit_mime: options.offers_eight_bit_mime,
            certificates: Some(LocalhostTls::for_host(host_name).server_certificates()),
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
        Self { server: server.expect("a running server"), shared }
    }

    pub(crate) fn mx_port(&self) -> u16 {
        self.server.address_of("mx").expect("the MX listener").port()
    }

    pub(crate) fn relay_port(&self) -> u16 {
        self.server.address_of("relay").expect("the relay listener").port()
    }

    pub(crate) fn connections(&self) -> usize {
        self.shared.connections.load(Ordering::SeqCst)
    }

    pub(crate) fn messages(&self) -> Vec<ReceivedMessage> {
        self.shared.messages().clone()
    }

    pub(crate) fn messages_to(&self, recipient: &str) -> Vec<ReceivedMessage> {
        let mut messages = self.messages();
        messages.retain(|message| message.recipients.iter().any(|known| known == recipient));
        messages
    }

    pub(crate) fn only_message(&self) -> ReceivedMessage {
        let mut messages = self.messages();
        assert_eq!(messages.len(), 1, "{messages:?}");
        messages.remove(0)
    }

    pub(crate) fn answer_recipients(&self, answer: impl Fn(&str) -> Option<Reply> + Send + Sync + 'static) {
        self.shared.behaviour().recipient_answer = Some(Arc::new(answer));
    }

    pub(crate) fn refuse_messages_with(&self, reply: Reply) {
        self.shared.behaviour().final_reply = Some(reply);
    }

    pub(crate) fn take_messages(&self) {
        self.shared.behaviour().final_reply = None;
    }

    pub(crate) fn accept_password(&self, password: &str) {
        self.shared.behaviour().password = Some(password.to_owned());
    }

    pub(crate) fn recipient_gate(&self) -> &Gate {
        &self.shared.recipient_gate
    }

    pub(crate) fn message_gate(&self) -> &Gate {
        &self.shared.message_gate
    }
}
