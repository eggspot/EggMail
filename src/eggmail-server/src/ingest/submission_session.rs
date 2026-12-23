use std::sync::Arc;

use eggmail_core::log::LogLevel;
use eggmail_core::{EmailAddress, ids};
use eggmail_smtp_protocol::{PlainCredentials, RcptParameters, Reply, replies as standard};
use eggmail_smtp_server::{Envelope, Message, Session, SessionHandler};
use eggmail_storage::StorageError;
use eggmail_storage::records::{MailboxPermission, MessageSource, SmtpCredential, Tenant};

use super::{IngestServices, replies};
use crate::mailboxes::own_addresses::OwnAddresses;
use crate::mailboxes::sending::{MailSendError, MailSendRefusal, MailSent, OutgoingMail};
use crate::security::app_passwords::{self, MailAccount};
use crate::security::auth_throttle::{mail_account_key, user_key};
use crate::security::passwords;
use crate::submission::{Submission, SubmissionError, SubmissionRefusal};

const LOG_SOURCE: &str = "ingest";
const NOT_ACCEPTED: &str = "message could not be accepted";
const NOT_AN_OWN_ADDRESS: Reply = Reply::fixed(550, Some("5.7.1"), "Send from an address of your own mailbox");
const MAY_NOT_SEND: Reply = Reply::fixed(550, Some("5.7.1"), "This mailbox may not send mail");
const NOT_ACTIVE: Reply = Reply::fixed(550, Some("5.7.1"), "This mailbox is suspended");
const MAILBOX_FULL: Reply =
    Reply::fixed(452, Some("4.2.2"), "Your mailbox is full, so the sent message cannot be kept: delete some mail");

enum SignedIn {
    Tenant(Tenant),
    Mailbox(Box<MailAccount>),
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

    async fn sign_in(
        &self,
        credentials: &PlainCredentials,
        known: Option<SmtpCredential>,
    ) -> Result<Option<SignedIn>, Reply> {
        let PlainCredentials { user_name, password, .. } = credentials;
        let app_passwords = &self.services.mail.app_passwords;
        let account = app_passwords.account_of(user_name, password).await.map_err(|error| self.failed(&error))?;
        if let Some(account) = account {
            return Ok(Some(SignedIn::Mailbox(Box::new(account))));
        }

        if known.is_none() && app_passwords::has_form(password) {
            return Ok(None);
        }

        let stored = known.as_ref().map(|credential| credential.password_hash.clone());
        let is_right = passwords::verify_in_background(password.clone(), stored).await;
        let Some(credential) = known.filter(|credential| is_right && credential.enabled) else {
            return Ok(None);
        };
        let tenant = self.services.config.tenant(credential.tenant_id).await.map_err(|error| self.failed(&error))?;
        Ok(tenant.filter(|tenant| tenant.enabled).map(SignedIn::Tenant))
    }

    fn failed(&self, error: &StorageError) -> Reply {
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
        let keys = if known.is_none() && app_passwords::has_form(&credentials.password) {
            vec![mail_account_key(session.remote.ip(), &credentials.user_name)]
        } else {
            vec![client_of(session), user_key(&credentials.user_name)]
        };
        let keys: Vec<&str> = keys.iter().map(String::as_str).collect();
        let check = self.services.throttle.check(&keys).await;
        if check.is_locked_out() {
            return Err(replies::LOCKED_OUT);
        }

        let known_name = known.as_ref().map(|credential| credential.user_name.clone());
        let Some(signed_in) = self.sign_in(&credentials, known).await? else {
            self.services.throttle.record_failure(&keys).await;
            return Err(standard::AUTH_FAILED);
        };
        self.services.throttle.record_success(&check, &keys).await;
        let name = match &signed_in {
            SignedIn::Tenant(_) => known_name.unwrap_or(credentials.user_name),
            SignedIn::Mailbox(account) => account.mailbox.address.clone(),
        };
        self.signed_in = Some(signed_in);
        Ok(name)
    }

    async fn check_sender(&mut self, _session: &Session, envelope: &Envelope) -> Result<(), Reply> {
        self.recipient_count = 0;
        match &self.signed_in {
            None => Err(standard::AUTH_REQUIRED),
            Some(SignedIn::Tenant(_)) => Ok(()),
            Some(SignedIn::Mailbox(account)) => {
                let account = MailAccount::clone(account);
                self.signed_in = Some(self.check_own_sender(account, &envelope.sender).await?);
                Ok(())
            }
        }
    }

    async fn check_recipient(
        &mut self,
        _session: &Session,
        _envelope: &Envelope,
        _recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        if self.signed_in.is_none() {
            return Err(standard::AUTH_REQUIRED);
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
            Some(SignedIn::Tenant(tenant)) => self.queue(tenant, session, message).await,
            Some(SignedIn::Mailbox(account)) => self.send_from_mailbox(account, session, message).await,
        }
    }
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
