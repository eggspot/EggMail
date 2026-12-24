pub mod bounce_session;
pub mod listeners;
pub mod replies;
pub mod submission_session;

use std::sync::Arc;

use eggmail_core::EmailAddress;
use eggmail_core::log::MtaLog;
use eggmail_smtp_protocol::{PlainCredentials, RcptParameters, Reply};
use eggmail_smtp_server::{Envelope, ListenerRole, Message, MessageSizeLimit, Session, SessionHandler, SmtpService};
use eggmail_storage::stores::config::ConfigStore;

use crate::bounces::BounceMailbox;
use crate::gateway::Gateway;
use crate::inbound::{InboundReceiver, InboundTransaction};
use crate::mailboxes::sending::MailboxSender;
use crate::security::app_passwords::AppPasswords;
use crate::security::auth_throttle::AuthThrottle;
use crate::submission::Submitter;
use bounce_session::BounceSession;
use submission_session::SubmissionSession;

pub type Wake = Arc<dyn Fn() + Send + Sync>;

pub struct MailSubmission {
    pub app_passwords: AppPasswords,
    pub sender: Arc<MailboxSender>,
}

pub struct IngestServices {
    pub config: ConfigStore,
    pub submitter: Arc<Submitter>,
    pub mail: MailSubmission,
    pub gateway: Arc<Gateway>,
    pub throttle: Arc<AuthThrottle>,
    pub bounces: Arc<BounceMailbox>,
    pub max_recipients: usize,
    pub wake_delivery: Wake,
    pub log: Arc<dyn MtaLog>,
}

pub struct Ingest {
    services: Arc<IngestServices>,
    inbound: Option<Arc<InboundReceiver>>,
}

pub enum IngestSession {
    Submission(SubmissionSession),
    Bounce(BounceSession),
    Inbound(InboundTransaction),
}

impl Ingest {
    pub fn new(services: IngestServices, inbound: Option<Arc<InboundReceiver>>) -> Self {
        Self { services: Arc::new(services), inbound }
    }
}

impl SmtpService for Ingest {
    type Handler = IngestSession;

    async fn connect(&self, session: &Session) -> Result<IngestSession, Reply> {
        let services = Arc::clone(&self.services);
        Ok(match (session.role, &self.inbound) {
            (ListenerRole::Submission, _) => IngestSession::Submission(SubmissionSession::new(services)),
            (ListenerRole::Inbound, Some(receiver)) => IngestSession::Inbound(receiver.connect(session)),
            (ListenerRole::Inbound | ListenerRole::Bounce, _) => IngestSession::Bounce(BounceSession::new(services)),
        })
    }
}

macro_rules! forward {
    ($session:expr, $handler:ident => $call:expr) => {
        match $session {
            IngestSession::Submission($handler) => $call.await,
            IngestSession::Bounce($handler) => $call.await,
            IngestSession::Inbound($handler) => $call.await,
        }
    };
}

impl SessionHandler for IngestSession {
    async fn authenticate(&mut self, session: &Session, credentials: PlainCredentials) -> Result<String, Reply> {
        forward!(self, handler => handler.authenticate(session, credentials))
    }

    async fn check_sender(&mut self, session: &Session, envelope: &Envelope) -> Result<(), Reply> {
        forward!(self, handler => handler.check_sender(session, envelope))
    }

    async fn check_recipient(
        &mut self,
        session: &Session,
        envelope: &Envelope,
        recipient: &EmailAddress,
        parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        forward!(self, handler => handler.check_recipient(session, envelope, recipient, parameters))
    }

    async fn start_message(&mut self, session: &Session, envelope: &Envelope) -> Result<MessageSizeLimit, Reply> {
        forward!(self, handler => handler.start_message(session, envelope))
    }

    async fn receive(&mut self, session: &Session, message: Message) -> Reply {
        forward!(self, handler => handler.receive(session, message))
    }

    fn message_refused(&mut self, session: &Session, reply: &Reply) {
        if let Self::Inbound(handler) = self {
            handler.message_refused(session, reply);
        }
    }
}
