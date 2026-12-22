use std::future::Future;
use std::net::SocketAddr;

use bytes::Bytes;
use eggmail_core::EmailAddress;
use eggmail_smtp_protocol::{MailParameters, PlainCredentials, RcptParameters, Reply};
use eggmail_tls::NegotiatedTls;
use time::OffsetDateTime;
use uuid::Uuid;

use crate::memory::{MemoryReservation, MemoryShare};
use crate::options::ListenerRole;

pub type MessageSizeLimit = Option<u64>;

#[derive(Debug)]
pub struct Session {
    pub id: Uuid,
    pub remote: SocketAddr,
    pub local: SocketAddr,
    pub listener: String,
    pub role: ListenerRole,
    pub connected_at: OffsetDateTime,
    pub client_name: Option<String>,
    pub tls: Option<NegotiatedTls>,
    pub user: Option<String>,
    pub(crate) memory: MemoryShare,
}

impl Session {
    pub fn reserve_memory(&self, bytes: u64) -> Option<MemoryReservation> {
        self.memory.reserve(bytes)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Envelope {
    pub sender: EmailAddress,
    pub parameters: MailParameters,
    pub recipients: Vec<EmailAddress>,
}

impl Envelope {
    pub(crate) fn empty() -> Self {
        Self { sender: EmailAddress::null(), parameters: MailParameters::default(), recipients: Vec::new() }
    }
}

#[derive(Debug)]
pub struct Message {
    pub envelope: Envelope,
    pub received_header: Vec<u8>,
    pub body: Bytes,
    pub received_at: OffsetDateTime,
    pub memory: MemoryReservation,
}

pub trait SmtpService: Send + Sync + 'static {
    type Handler: SessionHandler;

    fn connect(&self, session: &Session) -> impl Future<Output = Result<Self::Handler, Reply>> + Send;
}

pub trait SessionHandler: Send + 'static {
    fn authenticate(
        &mut self,
        session: &Session,
        credentials: PlainCredentials,
    ) -> impl Future<Output = Result<String, Reply>> + Send;

    fn check_sender(
        &mut self,
        session: &Session,
        envelope: &Envelope,
    ) -> impl Future<Output = Result<(), Reply>> + Send;

    fn check_recipient(
        &mut self,
        session: &Session,
        envelope: &Envelope,
        recipient: &EmailAddress,
        parameters: &RcptParameters,
    ) -> impl Future<Output = Result<(), Reply>> + Send;

    fn start_message(
        &mut self,
        _session: &Session,
        _envelope: &Envelope,
    ) -> impl Future<Output = Result<MessageSizeLimit, Reply>> + Send {
        async { Ok(None) }
    }

    fn receive(&mut self, session: &Session, message: Message) -> impl Future<Output = Reply> + Send;

    fn message_refused(&mut self, _session: &Session, _reply: &Reply) {}
}
