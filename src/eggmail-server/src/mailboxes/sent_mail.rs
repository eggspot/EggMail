use std::sync::Arc;
use std::time::Duration;

use aws_lc_rs::digest::{SHA256, digest};
use bytes::Bytes;
use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::{EmailAddress, hex, ids};
use eggmail_dsn::{DeliveryAction, DeliveryReport, ReportedRecipient};
use eggmail_mime::{MessageHeaderEditor, header_names};
use eggmail_storage::Storage;
use eggmail_storage::records::{
    MailDestination, MailDuplicateRule, MailFlags, MailFolderRole, MailMessage, MailMessageKind, Mailbox,
    MailboxStatus, NewMailMessage, SentMailOutcome, SentMailState,
};
use serde::{Deserialize, Serialize};
use tokio::time::{MissedTickBehavior, interval};
use uuid::Uuid;

use super::delivery::MailboxDelivery;
use super::mail_content::{MailContent, Placement, json_of};
use super::metrics;
use super::sent_delivery::{RecipientDelivery, SentDelivery};
use crate::error::{Result, ServerError};
use crate::stored_bodies::StoredBodies;

const LOG_SOURCE: &str = "mailboxes";
const LEASE_NAME: &str = "sent-mail";
const LEASE: Duration = Duration::from_mins(5);
const BETWEEN_LOOKS: Duration = Duration::from_secs(2);
const OUTCOMES_AT_ONCE: usize = 200;
const TOKEN_BYTES: usize = 12;
const EXPIRED_STATUS: &str = "4.4.7";
const SUPPRESSED_STATUS: &str = "5.1.1";
const UNSPECIFIED_FAILURE_STATUS: &str = "5.0.0";

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UndeliveredNotice {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subject: Option<String>,
    pub recipients: Vec<RecipientDelivery>,
}

pub struct SentMailUpdates {
    storage: Arc<Storage>,
    bodies: StoredBodies,
    delivery: MailboxDelivery,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
    host_name: String,
    owner: String,
}

impl SentMailUpdates {
    pub fn new(
        storage: Arc<Storage>,
        bodies: StoredBodies,
        delivery: MailboxDelivery,
        clock: Arc<dyn Clock>,
        log: Arc<dyn MtaLog>,
        host_name: impl Into<String>,
    ) -> Self {
        let owner = format!("{LEASE_NAME}-{}", ids::compact(ids::new_id()));
        Self { storage, bodies, delivery, clock, log, host_name: host_name.into(), owner }
    }

    pub async fn run(&self) {
        let mut ticks = interval(BETWEEN_LOOKS);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        loop {
            ticks.tick().await;
            if let Err(error) = self.run_once().await {
                let message = "the delivery state of sent mail could not be updated; it is tried again";
                self.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
            }
        }
    }

    pub async fn run_once(&self) -> Result<usize> {
        let queue = &self.storage.queue;
        if queue.sent_mail_outcomes(1).await?.is_empty() {
            return Ok(0);
        }

        let mut applied = 0;
        while self.is_in_charge().await? {
            let outcomes = queue.sent_mail_outcomes(OUTCOMES_AT_ONCE).await?;
            for of_message in by_message(&outcomes) {
                self.apply(&of_message).await?;
                let ids: Vec<_> = of_message.iter().map(|outcome| outcome.id).collect();
                queue.forget_sent_mail_outcomes(&ids).await?;
                applied += ids.len();
            }

            if outcomes.len() < OUTCOMES_AT_ONCE {
                break;
            }
        }

        self.storage.config.release_lease(LEASE_NAME, &self.owner).await?;
        Ok(applied)
    }

    async fn apply(&self, outcomes: &[&SentMailOutcome]) -> Result<()> {
        let Some(first) = outcomes.first() else {
            return Ok(());
        };
        let config = &self.storage.config;
        let mailbox = match self.storage.mail.mailbox_of_sent(first.message_id).await? {
            Some(mailbox_id) => config.mailbox(mailbox_id).await?,
            None => config.mailbox_by_address(&first.sender).await?,
        };
        let of_same_tenant = |mailbox: &Mailbox| mailbox.tenant_id == first.tenant_id;
        let Some(mailbox) = mailbox.filter(of_same_tenant).filter(|one| one.status != MailboxStatus::Deleted) else {
            return Ok(());
        };

        let applied: Arc<[SentMailOutcome]> = outcomes.iter().map(|outcome| (*outcome).clone()).collect();
        let change = move |json: Option<&str>| {
            let mut delivery = SentDelivery::of_json(json);
            applied.iter().for_each(|outcome| delivery.apply(outcome));
            json_of(&delivery)
        };
        let sent = self.storage.mail.set_delivery(mailbox.id, first.message_id, Arc::new(change)).await?;
        let failures: Vec<_> = outcomes.iter().copied().filter(|outcome| outcome.state.is_failure()).collect();
        if !failures.is_empty() {
            self.notify(&mailbox, sent.as_ref(), &failures).await?;
        }

        Ok(())
    }

    async fn notify(
        &self,
        mailbox: &Mailbox,
        sent: Option<&MailMessage>,
        failures: &[&SentMailOutcome],
    ) -> Result<()> {
        let now = self.clock.now();
        let original = match sent {
            Some(sent) => self.original_of(mailbox.id, sent.id).await?,
            None => Bytes::new(),
        };
        let raw = match self.report(mailbox, sent, failures, &original) {
            Ok(raw) => raw,
            Err(error) => {
                let message = "a notice about undelivered mail could not be written";
                self.log.write(LogLevel::Error, LOG_SOURCE, message, Some(&error));
                return Ok(());
            }
        };
        let placement = Placement {
            destination: MailDestination::Role(MailFolderRole::Inbox),
            kind: MailMessageKind::Notice,
            flags: MailFlags::NONE,
            received_at: now,
        };
        let notice = UndeliveredNotice {
            message_id: sent.map(|sent| ids::compact(sent.id)),
            subject: sent.and_then(|sent| sent.subject.clone()),
            recipients: failures.iter().map(|failure| RecipientDelivery::of(failure)).collect(),
        };
        let content = MailContent::read(raw);
        let message = NewMailMessage {
            delivery_json: Some(json_of(&notice)),
            duplicate_rule: MailDuplicateRule::SameIdInFolder,
            ..content.for_mailbox(ids::new_id_at(now), mailbox, placement)
        };
        if self.delivery.deliver_notice(mailbox, message).await? {
            metrics::NOTICES.add(1);
        }

        Ok(())
    }

    fn report(
        &self,
        mailbox: &Mailbox,
        sent: Option<&MailMessage>,
        failures: &[&SentMailOutcome],
        original: &[u8],
    ) -> Result<Bytes> {
        let to = EmailAddress::parse(&mailbox.address, true).map_err(ServerError::of)?;
        let now = self.clock.now();
        let sent_at = sent.map_or(now, |sent| sent.received_at);
        let recipients = failures.iter().filter_map(|failure| reported(failure)).collect();
        let report =
            DeliveryReport::new(&self.host_name, to, DeliveryAction::Failed, recipients, original, sent_at, now);
        let report = DeliveryReport { token: Some(token_of(failures)), ..report };
        let raw = report.to_bytes().map_err(ServerError::of)?;
        let Some(answered) = sent.and_then(|sent| sent.message_id_header.as_deref()) else {
            return Ok(raw.into());
        };
        let mut editor = MessageHeaderEditor::new(&raw);
        let threaded = editor
            .prepend(header_names::REFERENCES, answered, true)
            .and_then(|editor| editor.prepend(header_names::IN_REPLY_TO, answered, true));
        Ok(match threaded {
            Ok(editor) => editor.to_bytes().into(),
            Err(_) => raw.clone().into(),
        })
    }

    async fn original_of(&self, mailbox_id: Uuid, message_id: Uuid) -> Result<Bytes> {
        let Some(body) = self.storage.mail.body(mailbox_id, message_id).await? else {
            return Ok(Bytes::new());
        };
        Ok(self.bodies.read(body.content).await.unwrap_or_default())
    }

    async fn is_in_charge(&self) -> Result<bool> {
        let now = self.clock.now();
        Ok(self.storage.config.acquire_lease(LEASE_NAME, &self.owner, LEASE, now).await?.is_some())
    }
}

fn by_message(outcomes: &[SentMailOutcome]) -> Vec<Vec<&SentMailOutcome>> {
    let mut messages: Vec<Vec<&SentMailOutcome>> = Vec::new();
    for outcome in outcomes {
        let known = messages.iter_mut().find(|of_message| of_message[0].message_id == outcome.message_id);
        match known {
            Some(of_message) => of_message.push(outcome),
            None => messages.push(vec![outcome]),
        }
    }

    messages
}

fn reported(failure: &SentMailOutcome) -> Option<ReportedRecipient> {
    let address = EmailAddress::parse(failure.recipient.as_deref()?, true).ok()?;
    let otherwise = match failure.state {
        SentMailState::Expired => EXPIRED_STATUS,
        SentMailState::Suppressed => SUPPRESSED_STATUS,
        _ => UNSPECIFIED_FAILURE_STATUS,
    };
    Some(ReportedRecipient {
        diagnostic: failure.message.clone(),
        remote_mta: failure.mx_host.clone(),
        last_attempt: Some(failure.at),
        ..ReportedRecipient::new(address, failure.enhanced_code.as_deref().unwrap_or(otherwise))
    })
}

fn token_of(failures: &[&SentMailOutcome]) -> String {
    let mut ids: Vec<_> = failures.iter().map(|failure| failure.id).collect();
    ids.sort_unstable();
    let bytes: Vec<u8> = ids.iter().flat_map(|id| *id.as_bytes()).collect();
    hex::encode(&digest(&SHA256, &bytes).as_ref()[..TOKEN_BYTES])
}
