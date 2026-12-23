use std::time::Duration;

use bytes::Bytes;
use eggmail_core::log::LogLevel;
use eggmail_core::secrets::SecretPurpose;
use eggmail_core::{EmailAddress, ids};
use eggmail_dsn::{DeliveryAction, DeliveryReport, ReportedRecipient};
use eggmail_gateway::held_mail::HeldMail;
use eggmail_mime::inspection;
use eggmail_storage::records::{AcceptedMessage, AcceptedRecipient, IdempotencyKey, InboundMessage, MessageSource};
use uuid::Uuid;

use super::sender_trust::vouches_for_sender;
use super::{Gateway, LOG_SOURCE};
use crate::error::{Result, ServerError};

const RETURN_LIFETIME: Duration = Duration::from_hours(48);

#[derive(Debug, Clone, Copy)]
pub struct ReturnReason {
    pub(super) name: &'static str,
    status: &'static str,
    explanation: &'static str,
}

pub(super) const REFUSED: ReturnReason = ReturnReason {
    name: "refused",
    status: "5.2.0",
    explanation: "The mail server of this address refused the message",
};
pub(super) const EXPIRED: ReturnReason = ReturnReason {
    name: "expired",
    status: "4.4.7",
    explanation: "The mail server of this address did not fetch the message in time",
};
pub(super) const LINK_ENDED: ReturnReason =
    ReturnReason { name: "link_ended", status: "5.1.1", explanation: "This address no longer exists" };

impl Gateway {
    pub(super) async fn return_to_sender(&self, message: &InboundMessage, reason: ReturnReason) -> Result<()> {
        let sender = EmailAddress::parse(&message.envelope_from, true).ok().filter(|sender| !sender.is_null());
        let sender = sender.filter(|sender| vouches_for_sender(&message.auth, sender.as_str()));
        let recipient = EmailAddress::parse(&message.envelope_to, true).ok();
        let (Some(sender), Some(recipient)) = (sender, recipient) else {
            self.note_dropped(message, reason);
            return Ok(());
        };

        let original = self.original_of(message).await?;
        let now = self.services.clock.now();
        let recipient = ReportedRecipient {
            diagnostic: Some(reason.explanation.to_owned()),
            ..ReportedRecipient::new(recipient, reason.status)
        };
        let host_name = self.services.host_name.as_str();
        let (action, received_at) = (DeliveryAction::Failed, message.received_at);
        let report =
            DeliveryReport::new(host_name, sender.clone(), action, vec![recipient], &original, received_at, now);
        let report = report.to_bytes().map_err(ServerError::of)?;
        let accepted = AcceptedMessage {
            message_id: ids::new_id_at(now),
            tenant_id: message.tenant_id,
            source: MessageSource::Bounce,
            envelope_from: EmailAddress::null(),
            recipients: vec![AcceptedRecipient { delivery_id: ids::new_id_at(now), address: sender }],
            headers_utf8: inspection::has_valid_utf8_headers(&report),
            raw: Bytes::from(report),
            received_at: now,
            expires_at: now + RETURN_LIFETIME,
            idempotency: Some(IdempotencyKey {
                key: format!("eggmail-gateway-return:{}", ids::compact(message.id)),
                fingerprint: None,
                lifetime: None,
            }),
            remote_address: None,
            authenticated: None,
            content: None,
            retain_raw: false,
            sending_domain: None,
            sending_domain_id: Some(Uuid::nil()),
            message_id_header: None,
            tags: Vec::new(),
        };
        self.services.storage.queue.accept(accepted).await?;
        (self.services.wake_delivery)();
        Ok(())
    }

    async fn original_of(&self, message: &InboundMessage) -> Result<Bytes> {
        let Some(stored) = self.services.storage.inbound.raw(message.tenant_id, message.id).await? else {
            return Ok(Bytes::new());
        };
        let sealed = self.services.bodies.read(stored).await.map_err(ServerError::of)?;
        match self.services.secrets.unprotect(&sealed, SecretPurpose::HeldMail) {
            Ok(content) => Ok(HeldMail::parse(&content.into()).map(|held| held.raw).unwrap_or_default()),
            Err(error) => {
                let message = format!("held message {} cannot be read any more", ids::compact(message.id));
                self.services.log.write(LogLevel::Error, LOG_SOURCE, &message, Some(&error));
                Ok(Bytes::new())
            }
        }
    }

    fn note_dropped(&self, message: &InboundMessage, reason: ReturnReason) {
        let (id, name) = (ids::compact(message.id), reason.name);
        let message = format!("held message {id} is dropped ({name}): nothing proves who sent it, so nobody is told");
        self.services.log.write(LogLevel::Information, LOG_SOURCE, &message, None);
    }
}
