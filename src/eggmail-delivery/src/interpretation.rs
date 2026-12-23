use eggmail_core::EmailAddress;
use eggmail_policy::{DeliveryClass, RemoteReply, RetryDecision, RouteResult, SmtpStage, classify};
use eggmail_smtp_client::{LocalFailure, Outcome, SendReport};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::records::{
    ClaimedDelivery, DeliveryAttempt, DeliveryOutcome, SuppressionReason, TlsInfo,
};
use eggmail_webhooks::events;
use time::OffsetDateTime;

use crate::metrics;
use crate::services::DeliveryServices;
use crate::transmission::{Attempted, Verdict};

#[cfg(test)]
mod tests;

const MAX_MESSAGE_CHARACTERS: usize = 1000;
const NO_FINAL_REPLY: Reply = Reply::fixed(451, Some("4.4.2"), "no final reply from the server");
const TOO_LARGE: Reply =
    Reply::fixed(552, Some("5.3.4"), "message exceeds the size limit of the receiving server");
const NO_SMTP_UTF8: Reply = Reply::fixed(
    553,
    Some("5.6.7"),
    "the receiving server does not support internationalized addresses (SMTPUTF8)",
);
const NO_EIGHT_BIT: Reply =
    Reply::fixed(554, Some("5.6.1"), "the receiving server does not accept 8-bit content");
const NOT_TRANSMITTABLE: Reply = Reply::fixed(554, Some("5.6.0"), "message could not be transmitted");

#[derive(Debug, Clone)]
pub(crate) struct Settled<'d> {
    pub(crate) delivery: &'d ClaimedDelivery,
    pub(crate) attempt: DeliveryAttempt,
    pub(crate) class: Option<DeliveryClass>,
}

impl Settled<'_> {
    pub(crate) fn is_delivered(&self) -> bool {
        self.attempt.outcome == DeliveryOutcome::Delivered
    }
}

struct Answer {
    reply: Reply,
    stage: SmtpStage,
    is_delivery: bool,
}

impl Answer {
    fn refusal(reply: Reply, stage: SmtpStage) -> Self {
        Self { reply, stage, is_delivery: false }
    }
}

pub(crate) struct Interpreter {
    services: DeliveryServices,
    retries_full_mailboxes: bool,
}

impl Interpreter {
    pub(crate) fn new(services: DeliveryServices, retries_full_mailboxes: bool) -> Self {
        Self { services, retries_full_mailboxes }
    }

    pub(crate) fn settle<'d>(&self, pending: &[&'d ClaimedDelivery], attempted: &Attempted) -> Vec<Settled<'d>> {
        let now = self.services.clock.now();
        let settle = |delivery: &&'d ClaimedDelivery| {
            let deciding = match &attempted.rest {
                Some(rest) if rest.recipients.contains(&delivery.recipient) => &rest.attempted,
                _ => attempted,
            };
            self.settle_one(delivery, deciding, now)
        };
        pending.iter().map(settle).collect()
    }

    fn settle_one<'d>(
        &self,
        delivery: &'d ClaimedDelivery,
        attempted: &Attempted,
        now: OffsetDateTime,
    ) -> Settled<'d> {
        let answer = match &attempted.verdict {
            Verdict::Aborted => return self.aborted(delivery, attempted.was_message_sent),
            Verdict::Answered(reply) => Answer::refusal(reply.clone(), attempted.stage),
            Verdict::Reported { report, refused_recipients } => {
                answer_to(&delivery.recipient, report, refused_recipients)
            }
        };
        let (class, outcome, message) = if answer.is_delivery {
            (DeliveryClass::Delivered, DeliveryOutcome::Delivered, text_of(&answer.reply))
        } else {
            self.classified(delivery, &answer, now)
        };
        let may_have_arrived = !answer.is_delivery
            && attempted.was_message_sent
            && attempted.result == RouteResult::ConnectionDropped;
        let hard_bounces = outcome == DeliveryOutcome::Failed && class.proves_recipient_is_gone();
        let attempt = DeliveryAttempt {
            smtp_code: Some(answer.reply.code()),
            enhanced_code: answer.reply.enhanced_code().map(str::to_owned),
            message: Some(message),
            mx_host: attempted.mx_host.clone(),
            route: attempted.route.clone(),
            tls: tls_info_of(attempted),
            duration: attempted.duration,
            possible_duplicate: delivery.possible_duplicate || may_have_arrived,
            suppress: hard_bounces.then_some(SuppressionReason::HardBounce),
            ..DeliveryAttempt::new(delivery.delivery_id, outcome, now)
        };
        Settled { class: Some(class), ..self.with_event(delivery, attempt) }
    }

    fn classified(
        &self,
        delivery: &ClaimedDelivery,
        answer: &Answer,
        now: OffsetDateTime,
    ) -> (DeliveryClass, DeliveryOutcome, String) {
        let reply = &answer.reply;
        let lines = reply.joined_lines(" ");
        let remote = RemoteReply { code: reply.code(), enhanced_code: reply.enhanced_code(), text: &lines };
        let class = match classify(&remote, answer.stage).class {
            DeliveryClass::Delivered => DeliveryClass::Transient,
            class => class,
        };
        let message = text_of(reply);
        let gives_up_on_full_mailbox = class == DeliveryClass::SoftBounceMailboxFull && !self.retries_full_mailboxes;
        if class.is_permanent_failure() || gives_up_on_full_mailbox {
            return (class, DeliveryOutcome::Failed, message);
        }

        let attempts_made = delivery.attempt + 1;
        let retry = &self.services.retry;
        match retry.next_attempt(attempts_made, now, delivery.expires_at, class, Some(&remote)) {
            RetryDecision::At(next_attempt_at) => (class, DeliveryOutcome::Deferred { next_attempt_at }, message),
            RetryDecision::Expire => {
                let message =
                    format!("delivery expired after {attempts_made} attempt(s); last response: {message}");
                (class, DeliveryOutcome::Expired, message)
            }
        }
    }

    pub(crate) fn without_sending<'d>(
        &self,
        delivery: &'d ClaimedDelivery,
        outcome: DeliveryOutcome,
        reply: Option<&Reply>,
        message: &str,
    ) -> Settled<'d> {
        let attempt = DeliveryAttempt {
            smtp_code: reply.map(Reply::code),
            enhanced_code: reply.and_then(Reply::enhanced_code).map(str::to_owned),
            message: Some(message.to_owned()),
            possible_duplicate: delivery.possible_duplicate,
            ..DeliveryAttempt::new(delivery.delivery_id, outcome, self.services.clock.now())
        };
        self.with_event(delivery, attempt)
    }

    pub(crate) fn held<'d>(
        &self,
        pending: &[&'d ClaimedDelivery],
        until: OffsetDateTime,
        reason: &str,
    ) -> Vec<Settled<'d>> {
        metrics::HELD.add(pending.len() as u64);
        self.back_in_queue(pending, until, reason)
    }

    pub(crate) fn back_in_queue<'d>(
        &self,
        pending: &[&'d ClaimedDelivery],
        until: OffsetDateTime,
        reason: &str,
    ) -> Vec<Settled<'d>> {
        let outcome = DeliveryOutcome::Held { next_attempt_at: until };
        pending.iter().map(|delivery| self.without_sending(delivery, outcome, None, reason)).collect()
    }

    pub(crate) fn aborted<'d>(&self, delivery: &'d ClaimedDelivery, may_have_arrived: bool) -> Settled<'d> {
        let message = "attempt aborted; the delivery is requeued unchanged";
        let mut settled = self.without_sending(delivery, DeliveryOutcome::AbortedBySwitch, None, message);
        settled.attempt.possible_duplicate |= may_have_arrived;
        settled
    }

    fn with_event<'d>(&self, delivery: &'d ClaimedDelivery, mut attempt: DeliveryAttempt) -> Settled<'d> {
        let webhooks = &self.services.storage.webhooks;
        let has_subscribers = events::type_for(attempt.outcome)
            .is_some_and(|event_type| webhooks.may_have_subscribers(delivery.tenant_id, event_type));
        if has_subscribers {
            attempt.webhook_events.extend(events::for_attempt(delivery, &attempt));
        }

        Settled { delivery, attempt, class: None }
    }
}

fn answer_to(recipient: &EmailAddress, report: &SendReport, refused: &[(EmailAddress, Reply)]) -> Answer {
    if let Outcome::NotSent(failure) = &report.outcome {
        return Answer::refusal(reply_to_local_failure(*failure), SmtpStage::MailFrom);
    }

    if let Some((_, reply)) = refused.iter().find(|(refused, _)| refused == recipient) {
        return Answer::refusal(reply.clone(), SmtpStage::RcptTo);
    }

    if let Outcome::SenderRefused(reply) = &report.outcome {
        return Answer::refusal(reply.clone(), SmtpStage::MailFrom);
    }

    let reply_to_recipient = report.recipients.iter().find(|answered| answered.recipient == *recipient);
    if let Some(refusal) = reply_to_recipient.filter(|answered| !answered.is_accepted()) {
        return Answer::refusal(refusal.reply.clone(), SmtpStage::RcptTo);
    }

    match &report.outcome {
        Outcome::DataRefused(reply) => Answer::refusal(reply.clone(), SmtpStage::Data),
        Outcome::Answered(reply) => Answer {
            is_delivery: reply.is_positive_completion() && reply_to_recipient.is_some(),
            reply: reply.clone(),
            stage: SmtpStage::EndOfData,
        },
        Outcome::NotSent(_) | Outcome::SenderRefused(_) | Outcome::NoRecipientAccepted => {
            Answer::refusal(NO_FINAL_REPLY, SmtpStage::EndOfData)
        }
    }
}

fn reply_to_local_failure(failure: LocalFailure) -> Reply {
    match failure {
        LocalFailure::MessageTooLarge => TOO_LARGE,
        LocalFailure::SmtpUtf8NotOffered => NO_SMTP_UTF8,
        LocalFailure::EightBitNotOffered => NO_EIGHT_BIT,
        LocalFailure::MalformedMessage => NOT_TRANSMITTABLE,
    }
}

fn text_of(reply: &Reply) -> String {
    let (code, lines) = (reply.code(), reply.joined_lines(" "));
    let mut text = match reply.enhanced_code() {
        Some(enhanced_code) => format!("{code} {enhanced_code} {lines}"),
        None => format!("{code} {lines}"),
    };
    if let Some((end, _)) = text.char_indices().nth(MAX_MESSAGE_CHARACTERS) {
        text.truncate(end);
    }

    text
}

fn tls_info_of(attempted: &Attempted) -> Option<TlsInfo> {
    let session = attempted.tls.as_ref()?;
    let (negotiated, peer) = (session.negotiated.as_ref(), session.peer.as_ref());
    let certificate = peer.and_then(|peer| peer.certificate.as_ref());
    Some(TlsInfo {
        used: session.is_encrypted(),
        version: negotiated.map(|tls| tls.protocol.to_owned()),
        cipher_suite: negotiated.map(|tls| tls.cipher_suite.clone()),
        peer_subject: certificate.map(|certificate| certificate.subject.clone()),
        peer_issuer: certificate.map(|certificate| certificate.issuer.clone()),
        peer_sha256: certificate.map(|certificate| certificate.sha256.clone()),
        policy_errors: peer.filter(|peer| !peer.problems.is_none()).map(|peer| peer.problems.to_string()),
        verified: session.is_verified(),
        policy_applied: attempted.policy.map(|policy| policy.to_string()),
        policy_id: None,
        start_tls_advertised: session.was_offered || attempted.fell_back_to_plaintext,
        plaintext_fallback: session.fell_back_to_plaintext || attempted.fell_back_to_plaintext,
    })
}
