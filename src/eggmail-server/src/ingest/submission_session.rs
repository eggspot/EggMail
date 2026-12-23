use std::sync::Arc;

use eggmail_core::log::LogLevel;
use eggmail_core::{EmailAddress, ids};
use eggmail_smtp_protocol::{PlainCredentials, RcptParameters, Reply, replies as standard};
use eggmail_smtp_server::{Envelope, Message, Session, SessionHandler};
use eggmail_storage::records::{MessageSource, Tenant};

use super::{IngestServices, replies};
use crate::security::auth_throttle::user_key;
use crate::security::passwords;
use crate::submission::{Submission, SubmissionError, SubmissionRefusal};

const LOG_SOURCE: &str = "ingest";

pub struct SubmissionSession {
    services: Arc<IngestServices>,
    tenant: Option<Tenant>,
    recipient_count: usize,
}

impl SubmissionSession {
    pub(super) fn new(services: Arc<IngestServices>) -> Self {
        Self { services, tenant: None, recipient_count: 0 }
    }

    async fn sign_in(&self, credentials: PlainCredentials) -> Result<Option<(Tenant, String)>, Reply> {
        let config = &self.services.config;
        let failed = |error| {
            self.services.log.write(LogLevel::Error, LOG_SOURCE, "credential lookup failed", Some(&error));
            replies::TEMPORARY_PROBLEM
        };
        let known = config.find_smtp_credential(&credentials.user_name).await.map_err(failed)?;
        let stored = known.as_ref().map(|credential| credential.password_hash.clone());
        let is_right = passwords::verify_in_background(credentials.password.clone(), stored).await;
        let Some(credential) = known.filter(|credential| is_right && credential.enabled) else {
            return Ok(None);
        };

        let tenant = config.tenant(credential.tenant_id).await.map_err(failed)?;
        Ok(tenant.filter(|tenant| tenant.enabled).map(|tenant| (tenant, credential.user_name)))
    }
}

impl SessionHandler for SubmissionSession {
    async fn authenticate(&mut self, session: &Session, credentials: PlainCredentials) -> Result<String, Reply> {
        let address = client_of(session);
        let user = user_key(&credentials.user_name);
        let keys = [address.as_str(), user.as_str()];
        let check = self.services.throttle.check(&keys).await;
        if check.is_locked_out() {
            return Err(replies::LOCKED_OUT);
        }

        let Some((tenant, user_name)) = self.sign_in(credentials).await? else {
            self.services.throttle.record_failure(&keys).await;
            return Err(standard::AUTH_FAILED);
        };
        self.services.throttle.record_success(&check, &keys).await;
        self.tenant = Some(tenant);
        Ok(user_name)
    }

    async fn check_sender(&mut self, _session: &Session, _envelope: &Envelope) -> Result<(), Reply> {
        self.recipient_count = 0;
        self.tenant.as_ref().map(|_| ()).ok_or(standard::AUTH_REQUIRED)
    }

    async fn check_recipient(
        &mut self,
        _session: &Session,
        _envelope: &Envelope,
        _recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        if self.tenant.is_none() {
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
        let Some(tenant) = &self.tenant else {
            return standard::AUTH_REQUIRED;
        };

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
                replies::to_failure(self.services.log.as_ref(), LOG_SOURCE, "message could not be accepted", &error)
            }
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
