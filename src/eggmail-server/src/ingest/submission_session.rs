use std::error::Error;
use std::sync::Arc;

use eggmail_core::log::LogLevel;
use eggmail_core::{EmailAddress, ids};
use eggmail_mime::{AddressEntry, HeaderId, MessageAddresses, MimeMessage};
use eggmail_smtp_protocol::{PlainCredentials, RcptParameters, Reply, replies as standard};
use eggmail_smtp_server::{Envelope, Message, Session, SessionHandler};
use eggmail_storage::records::{MailboxPermission, MessageSource, SmtpCredential, Tenant};

use super::{IngestServices, replies};
use crate::api::query::parse_id;
use crate::error::Result as ServerResult;
use crate::gateway::LinkedServer;
use crate::mailboxes::own_addresses::{OwnAddresses, comparable};
use crate::mailboxes::sending::{MailSendError, MailSendRefusal, MailSent, OutgoingMail};
use crate::security::api_keys::KeyKind;
use crate::security::app_passwords::{self, MailAccount};
use crate::security::auth_throttle::{mail_account_key, user_key};
use crate::security::passwords::HashingPlace;
use crate::submission::{Submission, SubmissionError, SubmissionRefusal, distinct};

const LOG_SOURCE: &str = "ingest";
const NOT_ACCEPTED: &str = "message could not be accepted";
const NOT_AN_OWN_ADDRESS: Reply = Reply::fixed(550, Some("5.7.1"), "Send from an address of your own mailbox");
const MAY_NOT_SEND: Reply = Reply::fixed(550, Some("5.7.1"), "This mailbox may not send mail");
const NOT_ACTIVE: Reply = Reply::fixed(550, Some("5.7.1"), "This mailbox is suspended");
const NOT_AN_ADDRESS_OF_THE_SERVER: Reply =
    Reply::fixed(550, Some("5.7.1"), "Send from an address this server is linked with");
const HAS_NOT_WRITTEN_FIRST: Reply =
    Reply::fixed(550, Some("5.7.1"), "An address on the shared domain writes only to people who wrote to it first");
const MAILBOX_FULL: Reply =
    Reply::fixed(452, Some("4.2.2"), "Your mailbox is full, so the sent message cannot be kept: delete some mail");

enum SignedIn {
    Program { user_name: String, tenant: Tenant },
    Mailbox(Box<MailAccount>),
    LinkedServer(Box<LinkedServer>),
}

pub struct SubmissionSession {
    services: Arc<IngestServices>,
    signed_in: Option<SignedIn>,
    recipient_count: usize,
}

impl SubmissionSession {
    pub(super) fn new(services: Arc<IngestServices>) -> Self {
        Self { services, signed_in: None, recipient_count: 0 }
    }

    async fn guarded(
        &self,
        keys: &[&str],
        sign_in: impl Future<Output = Result<Option<SignedIn>, Reply>> + Send,
    ) -> Result<SignedIn, Reply> {
        let throttle = &self.services.throttle;
        let check = throttle.check(keys).await;
        if check.is_locked_out() {
            return Err(replies::LOCKED_OUT);
        }

        let Some(signed_in) = sign_in.await? else {
            throttle.record_failure(keys).await;
            return Err(standard::AUTH_FAILED);
        };
        throttle.record_success(&check, keys).await;
        Ok(signed_in)
    }

    async fn open_with_secret(&self, credentials: &PlainCredentials) -> Result<Option<SignedIn>, Reply> {
        let PlainCredentials { user_name, password, .. } = credentials;
        if is_secret_of_a_server(password) {
            let server = self.services.gateway.sign_in(password).await.map_err(|error| self.failed(&error))?;
            let server = server.filter(|server| parse_id(user_name) == Some(server.link.id));
            return Ok(server.map(|server| SignedIn::LinkedServer(Box::new(server))));
        }

        let app_passwords = &self.services.mail.app_passwords;
        let account = app_passwords.account_of(user_name, password).await.map_err(|error| self.failed(&error))?;
        Ok(account.map(|account| SignedIn::Mailbox(Box::new(account))))
    }

    async fn open_for_program(
        &self,
        place: &HashingPlace,
        password: &str,
        known: Option<SmtpCredential>,
    ) -> Result<Option<SignedIn>, Reply> {
        let stored = known.as_ref().map(|credential| credential.password_hash.clone());
        let is_right = place.verify(password.to_owned(), stored).await;
        let Some(credential) = known.filter(|credential| is_right && credential.enabled) else {
            return Ok(None);
        };
        let tenant = self.services.config.tenant(credential.tenant_id).await.map_err(|error| self.failed(&error))?;
        let tenant = tenant.filter(|tenant| tenant.enabled);
        Ok(tenant.map(|tenant| SignedIn::Program { user_name: credential.user_name, tenant }))
    }

    fn failed(&self, error: &(dyn Error + 'static)) -> Reply {
        self.services.log.write(LogLevel::Error, LOG_SOURCE, "credential lookup failed", Some(error));
        replies::TEMPORARY_PROBLEM
    }

    async fn check_own_sender(&mut self, account: MailAccount, sender: &EmailAddress) -> Result<SignedIn, Reply> {
        let app_passwords = &self.services.mail.app_passwords;
        let account = app_passwords.still_open(&account).await.map_err(|error| self.failed(&error))?;
        let account = account.ok_or(standard::AUTH_REQUIRED)?;
        if !account.permission.includes(MailboxPermission::Send) {
            return Err(MAY_NOT_SEND);
        }

        if !sender.is_null() {
            let own = OwnAddresses::of(&self.services.config, account.mailbox.id).await;
            if !own.map_err(|error| self.failed(&error))?.contains(sender.as_str()) {
                return Err(NOT_AN_OWN_ADDRESS);
            }
        }

        Ok(SignedIn::Mailbox(Box::new(account)))
    }

    async fn check_linked_sender(&mut self, server: &LinkedServer, sender: &EmailAddress) -> Result<SignedIn, Reply> {
        let server = self.services.gateway.still_linked(server.link.id).await.map_err(|error| self.failed(&error))?;
        let server = server.ok_or(standard::AUTH_REQUIRED)?;
        let addresses = self.addresses_of(&server).await.map_err(|error| self.failed(&error))?;
        if !addresses.contains(&comparable(sender.as_str())) {
            return Err(NOT_AN_ADDRESS_OF_THE_SERVER);
        }

        Ok(SignedIn::LinkedServer(Box::new(server)))
    }

    async fn addresses_of(&self, server: &LinkedServer) -> ServerResult<Vec<String>> {
        let addresses = self.services.config.gateway_addresses(Some(server.link.id)).await?;
        Ok(addresses.into_iter().map(|address| address.address).collect())
    }

    async fn queue(&self, tenant: &Tenant, session: &Session, message: Message) -> Reply {
        let submission = Submission {
            message_id: None,
            tenant,
            source: MessageSource::Smtp,
            envelope_from: message.envelope.sender,
            recipients: message.envelope.recipients,
            message: message.body,
            received_header: &message.received_header,
            remote_address: Some(client_of(session)),
            authenticated: session.user.clone(),
            idempotency: None,
            store_attachments: None,
            tags: Vec::new(),
        };
        match self.services.submitter.submit(submission).await {
            Ok(result) => {
                (self.services.wake_delivery)();
                Reply::new(250, Some("2.0.0"), format!("Queued as {}", ids::compact(result.message_id())))
            }
            Err(SubmissionError::Refused(refusal)) => reply_to(&refusal),
            Err(SubmissionError::Failed(error)) => {
                replies::to_failure(self.services.log.as_ref(), LOG_SOURCE, NOT_ACCEPTED, &error)
            }
        }
    }

    async fn send_for_server(&self, server: &LinkedServer, session: &Session, message: Message) -> Reply {
        match self.queue_for_server(server, session, message).await {
            Ok(reply) => reply,
            Err(error) => replies::to_failure(self.services.log.as_ref(), LOG_SOURCE, NOT_ACCEPTED, &error),
        }
    }

    async fn queue_for_server(
        &self,
        server: &LinkedServer,
        session: &Session,
        message: Message,
    ) -> ServerResult<Reply> {
        let addresses = self.addresses_of(server).await?;
        if !shows_only(&addresses, &message.body) {
            return Ok(NOT_AN_ADDRESS_OF_THE_SERVER);
        }

        let (gateway, link_id, counted_at) = (&self.services.gateway, server.link.id, message.received_at);
        let recipients = distinct(message.envelope.recipients);
        let count = recipients.len() as i64;
        if !gateway.count_recipients(link_id, count, counted_at).await? {
            let limit = gateway.settings().daily_send_limit;
            let text = format!("This server may write to {limit} recipients a day");
            return Ok(Reply::new(450, Some("4.7.1"), text));
        }

        let submission = Submission {
            message_id: None,
            tenant: &server.tenant,
            source: MessageSource::Gateway,
            envelope_from: message.envelope.sender,
            recipients,
            message: message.body,
            received_header: &[],
            remote_address: None,
            authenticated: session.user.clone(),
            idempotency: None,
            store_attachments: Some(false),
            tags: Vec::new(),
        };
        let submitted = self.services.submitter.submit(submission).await;
        if submitted.is_err() {
            gateway.take_back_recipients(link_id, count, counted_at).await?;
        }

        match submitted {
            Ok(result) => {
                (self.services.wake_delivery)();
                Ok(Reply::new(250, Some("2.0.0"), format!("Queued as {}", ids::compact(result.message_id()))))
            }
            Err(SubmissionError::Refused(refusal)) => Ok(reply_to(&refusal)),
            Err(SubmissionError::Failed(error)) => Err(error),
        }
    }

    async fn send_from_mailbox(&self, account: &MailAccount, session: &Session, message: Message) -> Reply {
        let mail = OutgoingMail {
            tenant: account.tenant.clone(),
            mailbox: account.mailbox.clone(),
            recipients: message.envelope.recipients,
            message: message.body,
            draft_id: None,
            original: None,
            received_header: message.received_header,
            remote_address: Some(client_of(session)),
            authenticated: session.user.clone(),
            idempotency: None,
        };
        match self.services.mail.sender.send(mail).await {
            Ok(MailSent::Queued(_) | MailSent::AlreadyQueued { .. }) => replies::ACCEPTED,
            Err(MailSendError::Refused(refusal)) => reply_to_mailbox(&refusal),
            Err(MailSendError::Failed(error)) => {
                replies::to_failure(self.services.log.as_ref(), LOG_SOURCE, NOT_ACCEPTED, &error)
            }
        }
    }
}

impl SessionHandler for SubmissionSession {
    async fn authenticate(&mut self, session: &Session, credentials: PlainCredentials) -> Result<String, Reply> {
        let known = self.services.config.find_smtp_credential(&credentials.user_name).await;
        let known = known.map_err(|error| self.failed(&error))?;
        let PlainCredentials { user_name, password, .. } = &credentials;
        let with_secret = if app_passwords::has_form(password) || is_secret_of_a_server(password) {
            let key = mail_account_key(session.remote.ip(), user_name);
            Some(self.guarded(&[&key], self.open_with_secret(&credentials)).await)
        } else {
            None
        };
        let signed_in = match with_secret {
            Some(Ok(signed_in)) => signed_in,
            Some(Err(refusal)) if known.is_none() => return Err(refusal),
            _ => {
                let (client, user) = (client_of(session), user_key(user_name));
                let place = HashingPlace::take().await;
                self.guarded(&[&client, &user], self.open_for_program(&place, password, known)).await?
            }
        };
        let name = match &signed_in {
            SignedIn::Program { user_name, .. } => user_name.clone(),
            SignedIn::Mailbox(account) => account.mailbox.address.clone(),
            SignedIn::LinkedServer(server) => ids::compact(server.link.id),
        };
        self.signed_in = Some(signed_in);
        Ok(name)
    }

    async fn check_sender(&mut self, _session: &Session, envelope: &Envelope) -> Result<(), Reply> {
        self.recipient_count = 0;
        match &self.signed_in {
            None => Err(standard::AUTH_REQUIRED),
            Some(SignedIn::Program { .. }) => Ok(()),
            Some(SignedIn::Mailbox(account)) => {
                let account = MailAccount::clone(account);
                self.signed_in = Some(self.check_own_sender(account, &envelope.sender).await?);
                Ok(())
            }
            Some(SignedIn::LinkedServer(server)) => {
                let server = LinkedServer::clone(server);
                self.signed_in = Some(self.check_linked_sender(&server, &envelope.sender).await?);
                Ok(())
            }
        }
    }

    async fn check_recipient(
        &mut self,
        _session: &Session,
        _envelope: &Envelope,
        recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        match &self.signed_in {
            None => return Err(standard::AUTH_REQUIRED),
            Some(SignedIn::LinkedServer(server)) if server.link.is_shared => {
                let writer = comparable(recipient.as_str());
                let has_written = self.services.config.is_gateway_correspondent(server.link.id, &writer).await;
                if !has_written.map_err(|error| self.failed(&error))? {
                    return Err(HAS_NOT_WRITTEN_FIRST);
                }
            }
            Some(_) => {}
        }

        self.recipient_count += 1;
        let max = self.services.max_recipients;
        if self.recipient_count > max {
            return Err(Reply::new(452, Some("4.5.3"), format!("Too many recipients: at most {max} per message")));
        }

        Ok(())
    }

    async fn receive(&mut self, session: &Session, message: Message) -> Reply {
        match &self.signed_in {
            None => standard::AUTH_REQUIRED,
            Some(SignedIn::Program { tenant, .. }) => self.queue(tenant, session, message).await,
            Some(SignedIn::Mailbox(account)) => self.send_from_mailbox(account, session, message).await,
            Some(SignedIn::LinkedServer(server)) => self.send_for_server(server, session, message).await,
        }
    }
}

fn is_secret_of_a_server(password: &str) -> bool {
    KeyKind::of_token(password) == Some(KeyKind::LinkedServer)
}

fn shows_only(addresses: &[String], message: &[u8]) -> bool {
    let message = MimeMessage::parse(message);
    let headers = message.headers();
    let shown = MessageAddresses::of(headers, message.limits());
    let is_own = |entry: &AddressEntry| addresses.contains(&comparable(&entry.address));
    headers.all(HeaderId::From).count() == 1
        && shown.from.len() == 1
        && shown.from.iter().chain(&shown.sender).all(is_own)
}

fn client_of(session: &Session) -> String {
    session.remote.ip().to_canonical().to_string()
}

fn reply_to(refusal: &SubmissionRefusal) -> Reply {
    match (refusal, refusal.rejection()) {
        (_, Some(rejection)) => {
            Reply::new(rejection.smtp_code, Some(rejection.enhanced_code), rejection.message.as_str())
        }
        (SubmissionRefusal::MessageTooLarge, _) => replies::MESSAGE_TOO_LARGE,
        _ => Reply::new(554, Some("5.6.0"), refusal.detail()),
    }
}

fn reply_to_mailbox(refusal: &MailSendRefusal) -> Reply {
    match refusal {
        MailSendRefusal::MailboxNotActive => NOT_ACTIVE,
        MailSendRefusal::SenderIsNotTheMailbox => NOT_AN_OWN_ADDRESS,
        MailSendRefusal::MailboxMayNotSend => MAY_NOT_SEND,
        MailSendRefusal::DailyLimitReached { limit } => {
            Reply::new(450, Some("4.7.1"), format!("This mailbox reached its {limit} recipients of today"))
        }
        MailSendRefusal::MailboxFull => MAILBOX_FULL,
        MailSendRefusal::Message(refusal) => reply_to(refusal),
    }
}
