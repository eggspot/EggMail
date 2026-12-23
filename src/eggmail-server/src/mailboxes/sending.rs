use std::collections::HashSet;
use std::error::Error;
use std::sync::Arc;

use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::{EmailAddress, ids};
use eggmail_mime::builder::generate_message_id;
use eggmail_mime::{AddressEntry, HeaderId, HeaderList, MessageHeaderEditor, MimeError, date, header_names};
use eggmail_storage::records::{
    IdempotencyKey, IntakeResult, MailContact, MailDestination, MailFlags, MailFolderRole, MailMessage,
    MailMessageKind, MailStoreResult, MailUpdate, Mailbox, MailboxStatus, MessageSource, NewMailMessage, Tenant,
};
use eggmail_storage::rules::inbound_routing::ascii_domain;
use eggmail_storage::{Storage, StorageError};
use time::OffsetDateTime;
use uuid::Uuid;

use super::mail_content::{MailContent, Placement, json_of};
use super::mail_writer::MailWriter;
use super::metrics;
use super::sent_delivery::SentDelivery;
use crate::error::ServerError;
use crate::ingest::Wake;
use crate::settings::mail::MailSettings;
use crate::submission::{Submission, SubmissionError, SubmissionRefusal, Submitter};

const LOG_SOURCE: &str = "mailboxes";

#[derive(Debug, Clone)]
pub struct OutgoingMail {
    pub tenant: Tenant,
    pub mailbox: Mailbox,
    pub recipients: Vec<EmailAddress>,
    pub message: Bytes,
    pub draft_id: Option<Uuid>,
    pub original: Option<OriginalMail>,
    pub received_header: Vec<u8>,
    pub remote_address: Option<String>,
    pub authenticated: Option<String>,
    pub idempotency: Option<IdempotencyKey>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OriginalMail {
    pub id: Uuid,
    pub mark: MailFlags,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MailSent {
    Queued(Box<MailMessage>),
    AlreadyQueued { outbound_message_id: Uuid, fingerprint: Option<String> },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailSendRefusal {
    MailboxNotActive,
    SenderIsNotTheMailbox,
    MailboxMayNotSend,
    DailyLimitReached { limit: i64 },
    MailboxFull,
    Message(SubmissionRefusal),
}

#[derive(Debug)]
pub enum MailSendError {
    Refused(MailSendRefusal),
    Failed(ServerError),
}

impl From<MailSendRefusal> for MailSendError {
    fn from(refusal: MailSendRefusal) -> Self {
        Self::Refused(refusal)
    }
}

impl From<ServerError> for MailSendError {
    fn from(error: ServerError) -> Self {
        Self::Failed(error)
    }
}

impl From<StorageError> for MailSendError {
    fn from(error: StorageError) -> Self {
        Self::Failed(error.into())
    }
}

pub struct MailboxSender {
    storage: Arc<Storage>,
    writer: MailWriter,
    submitter: Arc<Submitter>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    settings: MailSettings,
    wake_delivery: Wake,
}

impl MailboxSender {
    pub fn new(
        storage: Arc<Storage>,
        writer: MailWriter,
        submitter: Arc<Submitter>,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
        settings: MailSettings,
        wake_delivery: Wake,
    ) -> Self {
        Self { storage, writer, submitter, clock, log, settings, wake_delivery }
    }

    pub fn daily_limit_of(&self, mailbox: &Mailbox) -> i64 {
        mailbox.daily_send_limit.unwrap_or(self.settings.daily_send_limit)
    }

    pub async fn send(self: &Arc<Self>, mail: OutgoingMail) -> Result<MailSent, MailSendError> {
        let sender = Arc::clone(self);
        let finished = tokio::spawn(async move { sender.send_to_the_end(mail).await }).await;
        let result =
            finished.unwrap_or_else(|stopped| Err(MailSendError::Failed(ServerError::new(stopped.to_string()))));
        let outcome = match &result {
            Ok(MailSent::Queued(_)) => "queued",
            Ok(MailSent::AlreadyQueued { .. }) => "duplicate",
            Err(MailSendError::Refused(_)) => "refused",
            Err(MailSendError::Failed(_)) => "failed",
        };
        metrics::SENT.add_for(&[outcome], 1);
        result
    }

    async fn send_to_the_end(&self, mut mail: OutgoingMail) -> Result<MailSent, MailSendError> {
        if mail.mailbox.status != MailboxStatus::Active {
            return Err(MailSendRefusal::MailboxNotActive.into());
        }

        mail.recipients = distinct(std::mem::take(&mut mail.recipients));
        let content = MailContent::read(completed(&mail.message, &mail.mailbox, &*self.clock)?);
        let from = self.checked_sender(&mail.mailbox, &content).await?;
        let recipients = mail.recipients.len() as i64;
        let now = self.clock.now();
        self.count(&mail.mailbox, recipients, now).await?;
        let sent = self.store_and_queue(&mail, &content, from, now).await;
        if !matches!(sent, Ok(MailSent::Queued(_))) {
            let refunded = self.storage.mail.try_count_send(mail.mailbox.id, -recipients, None, now).await;
            self.warn_when_failed("a refused message still counts as sent today", refunded);
        }

        if let Ok(MailSent::Queued(_)) = &sent {
            (self.wake_delivery)();
            self.finish_original(&mail, now).await;
        }

        sent
    }

    async fn checked_sender(&self, mailbox: &Mailbox, content: &MailContent) -> Result<EmailAddress, MailSendError> {
        let headers = HeaderList::parse(&content.raw);
        let from_headers = headers.all(HeaderId::From).count();
        let own = self.storage.config.mailbox_addresses(mailbox.id).await?;
        let is_own = |entry: &AddressEntry| {
            let address = comparable(&entry.address);
            own.iter().any(|one| one.address == address)
        };
        let ([from], true) = (content.addresses.from.as_slice(), from_headers == 1) else {
            return Err(MailSendRefusal::SenderIsNotTheMailbox.into());
        };
        if !is_own(from) || !content.addresses.sender.iter().all(is_own) {
            return Err(MailSendRefusal::SenderIsNotTheMailbox.into());
        }

        EmailAddress::parse(&from.address, true).map_err(|_| MailSendRefusal::SenderIsNotTheMailbox.into())
    }

    async fn count(&self, mailbox: &Mailbox, recipients: i64, now: OffsetDateTime) -> Result<(), MailSendError> {
        let limit = self.daily_limit_of(mailbox);
        if limit == 0 {
            return Err(MailSendRefusal::MailboxMayNotSend.into());
        }

        let mail = &self.storage.mail;
        mail.ensure_mailbox(mailbox.tenant_id, mailbox.id, now).await?;
        if !mail.try_count_send(mailbox.id, recipients, Some(limit), now).await? {
            return Err(MailSendRefusal::DailyLimitReached { limit }.into());
        }

        Ok(())
    }

    async fn store_and_queue(
        &self,
        mail: &OutgoingMail,
        content: &MailContent,
        from: EmailAddress,
        now: OffsetDateTime,
    ) -> Result<MailSent, MailSendError> {
        let outbound_message_id = ids::new_id_at(now);
        let copy = self.copy_for_sent(mail, content, outbound_message_id, now);
        let copy = match self.writer.add(vec![copy]).await?.into_iter().next() {
            Some(MailStoreResult::Stored(copy)) => copy,
            Some(MailStoreResult::OverQuota) => return Err(MailSendRefusal::MailboxFull.into()),
            _ => return Err(ServerError::new("a mailbox has no folder for the mail it sends").into()),
        };
        let submission = Submission {
            message_id: Some(outbound_message_id),
            tenant: &mail.tenant,
            source: MessageSource::Mailbox,
            envelope_from: from,
            recipients: mail.recipients.clone(),
            message: content.raw.clone(),
            received_header: &mail.received_header,
            remote_address: mail.remote_address.clone(),
            authenticated: mail.authenticated.clone(),
            idempotency: mail.idempotency.clone(),
            store_attachments: Some(false),
            tags: Vec::new(),
        };
        let refused = match self.submitter.submit(submission).await {
            Ok(IntakeResult::Accepted(_)) => return Ok(MailSent::Queued(copy)),
            Ok(IntakeResult::DuplicateIdempotencyKey { message_id, fingerprint }) => {
                Ok(MailSent::AlreadyQueued { outbound_message_id: message_id, fingerprint })
            }
            Err(SubmissionError::Refused(refusal)) => Err(MailSendRefusal::Message(refusal).into()),
            Err(SubmissionError::Failed(error)) => Err(MailSendError::Failed(error)),
        };
        let deleted = self.storage.mail.delete(mail.mailbox.id, &[copy.id], now).await;
        self.warn_when_failed("the copy of a message that was not sent stays in the Sent folder", deleted);
        refused
    }

    fn copy_for_sent(
        &self,
        mail: &OutgoingMail,
        content: &MailContent,
        outbound_message_id: Uuid,
        now: OffsetDateTime,
    ) -> NewMailMessage {
        let placement = Placement {
            destination: MailDestination::Role(MailFolderRole::Sent),
            kind: MailMessageKind::Sent,
            flags: MailFlags::SEEN,
            received_at: now,
        };
        let contact = |entry: &AddressEntry| MailContact { address: entry.address.clone(), name: entry.name.clone() };
        NewMailMessage {
            outbound_message_id: Some(outbound_message_id),
            delivery_json: Some(json_of(&SentDelivery::starting(&mail.recipients))),
            quota_bytes: Some(mail.mailbox.quota_bytes.unwrap_or(self.settings.default_quota_bytes)),
            written_to: content.addresses.recipients().map(contact).collect(),
            ..content.for_mailbox(ids::new_id_at(now), &mail.mailbox, placement)
        }
    }

    async fn finish_original(&self, mail: &OutgoingMail, now: OffsetDateTime) {
        let store = &self.storage.mail;
        if let Some(OriginalMail { id, mark }) = mail.original {
            let update = MailUpdate { set: mark, ..MailUpdate::default() };
            let marked = store.update(mail.mailbox.id, &[id], update, now).await;
            self.warn_when_failed("an answered message could not be marked", marked);
        }

        if let Some(draft_id) = mail.draft_id {
            let deleted = self.delete_draft(mail.mailbox.id, draft_id, now).await;
            self.warn_when_failed("the draft of a sent message could not be deleted", deleted);
        }
    }

    async fn delete_draft(&self, mailbox_id: Uuid, draft_id: Uuid, now: OffsetDateTime) -> Result<(), StorageError> {
        let store = &self.storage.mail;
        let draft = store.message(mailbox_id, draft_id).await?;
        if draft.is_some_and(|draft| draft.flags.contains(MailFlags::DRAFT)) {
            store.delete(mailbox_id, &[draft_id], now).await?;
        }

        Ok(())
    }

    fn warn_when_failed<T, E: Error + 'static>(&self, message: &str, result: Result<T, E>) {
        if let Err(error) = result {
            self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
        }
    }
}

fn completed(message: &Bytes, mailbox: &Mailbox, clock: &dyn Clock) -> Result<Bytes, ServerError> {
    let headers = HeaderList::parse(message);
    let (has_id, has_date) = (headers.contains(HeaderId::MessageId), headers.contains(HeaderId::Date));
    if has_id && has_date {
        return Ok(message.clone());
    }

    let complete = || -> Result<Vec<u8>, MimeError> {
        let mut editor = MessageHeaderEditor::new(message);
        if !has_id {
            let domain = mailbox.address.rsplit('@').next().unwrap_or_default();
            editor.prepend(header_names::MESSAGE_ID, &generate_message_id(domain, clock)?, false)?;
        }

        if !has_date {
            editor.prepend(header_names::DATE, &date::format(clock.now()), false)?;
        }

        Ok(editor.to_bytes())
    };
    let failed = |error| ServerError::new("the headers of the message could not be completed").caused_by(error);
    complete().map(Bytes::from).map_err(failed)
}

fn comparable(address: &str) -> String {
    match address.rsplit_once('@') {
        Some((local_part, domain)) => format!("{}@{}", local_part.to_lowercase(), ascii_domain(domain)),
        None => String::new(),
    }
}

fn distinct(recipients: Vec<EmailAddress>) -> Vec<EmailAddress> {
    let mut seen = HashSet::with_capacity(recipients.len());
    recipients.into_iter().filter(|recipient| seen.insert(recipient.clone())).collect()
}
