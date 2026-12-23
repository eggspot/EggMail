use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::Clock;
use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::{EmailAddress, ids};
use eggmail_dsn::{
    BounceToken, BounceTokens, DeliveryStatus, DestinationCheck, FeedbackReport, InboundReport, RecipientStatus,
    ReportContent,
};
use eggmail_mime::MimeLimits;
use eggmail_policy::{RemoteReply, SmtpStage, classify};
use eggmail_storage::Storage;
use eggmail_storage::instants::hour_start;
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{
    AttemptWindow, LateReport, MessageEventType, SentMailOutcome, SentMailState, StatCounter, StatKey, Suppression,
    SuppressionReason,
};
use eggmail_webhooks::events::{self, ReportedOutcome};
use time::OffsetDateTime;
use uuid::Uuid;

use super::metrics;
use crate::error::Result;

pub const MAX_TOKEN_AGE: Duration = Duration::from_hours(14 * 24);
const MAX_TOKEN_AGE_DAYS: u64 = 14;
const ATTEMPT_SLACK_BEFORE: Duration = Duration::from_mins(5);
const ATTEMPT_SLACK_AFTER: Duration = Duration::from_hours(2);
const SECONDS_PER_DAY: u64 = 24 * 60 * 60;
const CODE_OF_AN_UNSTATED_FAILURE: u16 = 550;
const COMPLAINT_TYPES: [&str; 2] = ["abuse", "fraud"];
const LOG_SOURCE: &str = "bounce";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReportOutcome {
    Ignored,
    Bounce,
    Complaint,
}

pub struct BounceProcessor {
    tokens: BounceTokens,
    storage: Arc<Storage>,
    clock: Arc<dyn Clock>,
    log: Arc<dyn MtaLog>,
}

struct ReportedRecipient {
    address: EmailAddress,
    message_id: Option<Uuid>,
}

struct Report<'a> {
    tenant_id: Uuid,
    token: &'a BounceToken,
    kind: &'static str,
    original_message_id: Option<&'a str>,
    details: LateReport,
}

impl BounceProcessor {
    pub fn new(tokens: BounceTokens, storage: Arc<Storage>, clock: Arc<dyn Clock>, log: Arc<dyn MtaLog>) -> Self {
        Self { tokens, storage, clock, log }
    }

    pub async fn process(&self, local_part: &str, message: &[u8]) -> Result<ReportOutcome> {
        let now = self.clock.now();
        let Some(token) = self.tokens.decode(local_part, now, MAX_TOKEN_AGE) else {
            return Ok(ReportOutcome::Ignored);
        };
        if self.storage.config.tenant(token.tenant_id).await?.is_none() {
            return Ok(ReportOutcome::Ignored);
        }

        match InboundReport::parse(message, &MimeLimits::default()).content {
            ReportContent::DeliveryStatus(status) => {
                self.record_bounces(&token, &status, now).await?;
                Ok(ReportOutcome::Bounce)
            }
            ReportContent::Feedback(feedback) => {
                self.record_complaint(&token, &feedback, now).await?;
                Ok(ReportOutcome::Complaint)
            }
            ReportContent::Unrecognized => Ok(ReportOutcome::Ignored),
        }
    }

    async fn record_bounces(&self, token: &BounceToken, status: &DeliveryStatus, now: OffsetDateTime) -> Result<()> {
        for failure in status.recipients.iter().filter(|recipient| recipient.is_permanent_failure()) {
            self.record_bounce(token, failure, status.original_message_id.as_deref(), now).await?;
        }

        Ok(())
    }

    async fn record_bounce(
        &self,
        token: &BounceToken,
        failure: &RecipientStatus,
        original_message_id: Option<&str>,
        now: OffsetDateTime,
    ) -> Result<()> {
        let diagnostic = failure.diagnostic.as_deref();
        let code = diagnostic.and_then(leading_reply_code);
        let report = Report {
            tenant_id: token.tenant_id,
            token,
            kind: "bounce",
            original_message_id,
            details: LateReport {
                smtp_code: code,
                enhanced_code: failure.status.clone(),
                message: failure.diagnostic.clone(),
                ..late_report(MessageEventType::Bounced, now)
            },
        };
        let named = [failure.final_recipient.as_deref(), failure.original_recipient.as_deref()];
        let Some(recipient) = self.choose_recipient(&report, &named).await? else {
            return Ok(());
        };

        let reply = RemoteReply {
            code: code.unwrap_or(CODE_OF_AN_UNSTATED_FAILURE),
            enhanced_code: failure.status.as_deref(),
            text: diagnostic.unwrap_or_default(),
        };
        if classify(&reply, SmtpStage::EndOfData).class.proves_recipient_is_gone() {
            self.suppress(token, &recipient, SuppressionReason::HardBounce, "async-bounce", now).await?;
        }

        let outcome = ReportedOutcome {
            message_id: recipient.message_id,
            recipient: Some(recipient.address.as_str()),
            original_message_id,
            enhanced_code: failure.status.as_deref(),
            response: diagnostic,
            feedback_type: None,
        };
        self.publish(token, events::BOUNCED, &outcome, now).await?;
        self.count(token, &recipient, StatCounter::HardBounce, now);
        self.tell_the_mailbox(&recipient, &report.details, now).await
    }

    async fn tell_the_mailbox(
        &self,
        recipient: &ReportedRecipient,
        failure: &LateReport,
        now: OffsetDateTime,
    ) -> Result<()> {
        let Some(message_id) = recipient.message_id else {
            return Ok(());
        };
        let Some(mailbox_id) = self.storage.mail.mailbox_of_sent(message_id).await? else {
            return Ok(());
        };
        let Some(mailbox) = self.storage.config.mailbox(mailbox_id).await? else {
            return Ok(());
        };
        let outcome = SentMailOutcome {
            id: ids::new_id_at(now),
            message_id,
            tenant_id: mailbox.tenant_id,
            sender: mailbox.address,
            recipient: Some(recipient.address.as_str().to_owned()),
            state: SentMailState::Failed,
            smtp_code: failure.smtp_code,
            enhanced_code: failure.enhanced_code.clone(),
            message: failure.message.clone(),
            mx_host: None,
            at: now,
        };
        Ok(self.storage.queue.add_sent_mail_outcome(&outcome).await?)
    }

    async fn record_complaint(
        &self,
        token: &BounceToken,
        feedback: &FeedbackReport,
        now: OffsetDateTime,
    ) -> Result<()> {
        let original_message_id = feedback.original_message_id.as_deref();
        let feedback_type = feedback.feedback_type.as_deref();
        let report = Report {
            tenant_id: token.tenant_id,
            token,
            kind: "complaint",
            original_message_id,
            details: LateReport {
                message: feedback.feedback_type.clone(),
                ..late_report(MessageEventType::Complained, now)
            },
        };
        let named = feedback.original_recipient.as_deref();
        let Some(recipient) = self.choose_recipient(&report, &[named]).await? else {
            if named.and_then(usable_address).is_none() {
                let message = "complaint without a usable original recipient was ignored";
                self.log.write(LogLevel::Information, LOG_SOURCE, message, None);
            }

            return Ok(());
        };

        if feedback_type.is_some_and(|reported| COMPLAINT_TYPES.contains(&reported)) {
            self.suppress(token, &recipient, SuppressionReason::Complaint, "feedback-loop", now).await?;
        }

        let outcome = ReportedOutcome {
            message_id: recipient.message_id,
            recipient: Some(recipient.address.as_str()),
            original_message_id,
            enhanced_code: None,
            response: None,
            feedback_type,
        };
        self.publish(token, events::COMPLAINED, &outcome, now).await?;
        self.count(token, &recipient, StatCounter::Complained, now);
        Ok(())
    }

    async fn choose_recipient(&self, report: &Report<'_>, named: &[Option<&str>]) -> Result<Option<ReportedRecipient>> {
        let mut in_domain: Vec<EmailAddress> = Vec::with_capacity(named.len());
        let mut names_another_domain = false;
        for address in named.iter().flatten().filter_map(|name| usable_address(name)) {
            if in_domain.iter().any(|earlier| key_of(earlier) == key_of(&address)) {
                continue;
            }

            match self.tokens.check_destination(report.token, address.domain()) {
                DestinationCheck::Unbound => {
                    let message_id = self.attach_if_possible(report, &address).await;
                    return Ok(Some(ReportedRecipient { address, message_id }));
                }
                DestinationCheck::Match => in_domain.push(address),
                DestinationCheck::Mismatch => names_another_domain = true,
            }
        }

        if in_domain.is_empty() {
            if names_another_domain {
                let why = "it names an address outside the domain its bounce address was issued for";
                self.ignore(report.kind, "outside_destination_domain", why);
            }

            return Ok(None);
        }

        self.confirm(report, in_domain).await
    }

    async fn confirm(&self, report: &Report<'_>, named: Vec<EmailAddress>) -> Result<Option<ReportedRecipient>> {
        if !self.storage.options().records_history() {
            return Ok(named.into_iter().next().map(|address| ReportedRecipient { address, message_id: None }));
        }

        let Some(original_message_id) = report.original_message_id.filter(|id| !id.trim().is_empty()) else {
            let why = "it quotes no Message-ID, so the history cannot confirm the address it names";
            self.ignore(report.kind, "no_message_id", why);
            return Ok(None);
        };
        for address in named {
            let claimed = LateReport {
                recipient: Some(key_of(&address)),
                attempted_within: Some(attempt_window(report.token.issued_at)),
                sending_domain_id_prefix: Some(report.token.domain_id_prefix),
                ..report.details.clone()
            };
            let history = &self.storage.history;
            if let Some(message_id) = history.attach_report(report.tenant_id, original_message_id, &claimed).await? {
                return Ok(Some(ReportedRecipient { address, message_id: Some(message_id) }));
            }
        }

        let why = "the message history does not show the address it names as a recipient of the message it quotes, \
                   attempted when its bounce address was issued";
        self.ignore(report.kind, "not_in_history", why);
        Ok(None)
    }

    async fn attach_if_possible(&self, report: &Report<'_>, address: &EmailAddress) -> Option<Uuid> {
        let original_message_id = report.original_message_id.filter(|id| !id.trim().is_empty())?;
        let details = LateReport { recipient: Some(key_of(address)), ..report.details.clone() };
        match self.storage.history.attach_report(report.tenant_id, original_message_id, &details).await {
            Ok(message_id) => message_id,
            Err(error) => {
                let message = "could not attach an asynchronous report to the message history";
                self.log.write(LogLevel::Warning, LOG_SOURCE, message, Some(&error));
                None
            }
        }
    }

    async fn suppress(
        &self,
        token: &BounceToken,
        recipient: &ReportedRecipient,
        reason: SuppressionReason,
        source: &str,
        now: OffsetDateTime,
    ) -> Result<()> {
        let suppression = Suppression {
            tenant_id: token.tenant_id,
            address: key_of(&recipient.address),
            reason,
            source: Some(source.to_owned()),
            created_at: now,
            message_id: None,
        };
        Ok(self.storage.config.add_suppression(&suppression).await?)
    }

    async fn publish(
        &self,
        token: &BounceToken,
        event_type: &str,
        outcome: &ReportedOutcome<'_>,
        now: OffsetDateTime,
    ) -> Result<()> {
        let draft = events::for_reported_outcome(event_type, outcome, now);
        self.storage.webhooks.enqueue(token.tenant_id, &draft, now).await?;
        Ok(())
    }

    fn count(&self, token: &BounceToken, recipient: &ReportedRecipient, counter: StatCounter, now: OffsetDateTime) {
        let key = StatKey {
            hour_start: hour_start(now),
            tenant_id: token.tenant_id,
            sending_domain: String::new(),
            recipient_domain: recipient.address.domain().to_lowercase(),
        };
        self.storage.statistics.add(key, counter, 1);
    }

    fn ignore(&self, kind: &str, reason: &str, why: &str) {
        metrics::REPORTS_IGNORED.add_for(&[kind, reason], 1);
        self.log.write(LogLevel::Information, LOG_SOURCE, &format!("{kind} ignored: {why}"), None);
    }
}

pub fn retention_warning(mode: HistoryMode, metadata_days: u32, queue_lifetime: Duration) -> Option<String> {
    let needed_days = (MAX_TOKEN_AGE + queue_lifetime).as_secs().div_ceil(SECONDS_PER_DAY);
    let is_short = mode == HistoryMode::Full && metadata_days > 0 && u64::from(metadata_days) < needed_days;
    is_short.then(|| {
        format!(
            "Retention:MetadataDays ({metadata_days}) is shorter than the {needed_days} days a message's bounce \
             address can be used ({MAX_TOKEN_AGE_DAYS} days after a delivery attempt, which can come up to \
             Queue:MaxLifetime after the message was received): a bounce or complaint that arrives after its message \
             left the history cannot be confirmed and is ignored."
        )
    })
}

pub fn attempt_window(issued_at: OffsetDateTime) -> AttemptWindow {
    AttemptWindow { from: issued_at - ATTEMPT_SLACK_BEFORE, until: issued_at + ATTEMPT_SLACK_AFTER }
}

fn late_report(event_type: MessageEventType, at: OffsetDateTime) -> LateReport {
    LateReport {
        event_type,
        at,
        recipient: None,
        smtp_code: None,
        enhanced_code: None,
        message: None,
        attempted_within: None,
        sending_domain_id_prefix: None,
    }
}

fn usable_address(text: &str) -> Option<EmailAddress> {
    EmailAddress::parse(text, true).ok().filter(|address| !address.is_null())
}

fn key_of(address: &EmailAddress) -> String {
    address.as_str().to_lowercase()
}

fn leading_reply_code(diagnostic: &str) -> Option<u16> {
    diagnostic.get(..3)?.parse().ok().filter(|code| (200..600).contains(code))
}
