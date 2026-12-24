use std::sync::Arc;

use eggmail_core::EmailAddress;
use eggmail_core::log::LogLevel;
use eggmail_smtp_protocol::{PlainCredentials, RcptParameters, Reply, replies as standard};
use eggmail_smtp_server::{Envelope, Message, Session, SessionHandler};

use super::{IngestServices, replies};
use crate::bounces::AddressKind;

const LOG_SOURCE: &str = "ingest";

pub struct BounceSession {
    services: Arc<IngestServices>,
}

impl BounceSession {
    pub(super) fn new(services: Arc<IngestServices>) -> Self {
        Self { services }
    }
}

impl SessionHandler for BounceSession {
    async fn authenticate(&mut self, _session: &Session, _credentials: PlainCredentials) -> Result<String, Reply> {
        Err(standard::AUTH_FAILED)
    }

    async fn check_sender(&mut self, _session: &Session, _envelope: &Envelope) -> Result<(), Reply> {
        Ok(())
    }

    async fn check_recipient(
        &mut self,
        session: &Session,
        _envelope: &Envelope,
        recipient: &EmailAddress,
        _parameters: &RcptParameters,
    ) -> Result<(), Reply> {
        match self.services.bounces.addresses.classify(recipient, session.remote.ip()).await {
            Ok(AddressKind::Bounce) => Ok(()),
            Ok(AddressKind::Refused | AddressKind::NotABounceAddress) => Err(replies::NO_SUCH_USER),
            Err(error) => {
                let message = "bounce recipient could not be checked";
                self.services.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
                Err(replies::TEMPORARY_PROBLEM)
            }
        }
    }

    async fn receive(&mut self, session: &Session, message: Message) -> Reply {
        let bounces = &self.services.bounces;
        match bounces.receive(&message.envelope.recipients, &message.body, session.remote.ip()).await {
            Ok(()) => replies::ACCEPTED,
            Err(error) => {
                replies::to_failure(self.services.log.as_ref(), LOG_SOURCE, "message could not be accepted", &error)
            }
        }
    }
}
