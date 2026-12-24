use std::fmt;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::message_trace::Span;
use eggmail_core::{AbortSignal, LogLevel, ids};
use eggmail_policy::destination_throttle::Throttled;
use eggmail_policy::{DeliveryClass, RouteResult, SendingDecision, ThrottleSignal};
use eggmail_smtp_protocol::Reply;
use eggmail_storage::StorageError;
use eggmail_storage::records::{ClaimedDelivery, DeliveryOutcome, MessageSource, SuppressionReason};
use time::OffsetDateTime;

use crate::bounce_addresses::BounceAddresses;
use crate::bounce_reports::BounceReports;
use crate::dkim_signers::DkimKeyUnavailable;
use crate::interpretation::{Interpreter, Settled};
use crate::options::DeliveryOptions;
use crate::outgoing_message::{OutgoingMessage, OutgoingMessageParts};
use crate::recording::ResultRecorder;
use crate::remote_delivery::{Consignment, RemoteDelivery, Routed};
use crate::sending_addresses::SendingAddresses;
use crate::services::DeliveryServices;
use crate::transmission::Attempted;
use crate::{metrics, tracing};

static MESSAGE_GONE: Reply = Reply::fixed(554, Some("5.3.0"), "message data is no longer available");
const REJECTED_BY_LIMIT_HOLD: Duration = Duration::from_secs(3_600);
const INTERNAL_ERROR_HOLD: Duration = Duration::from_secs(30);
const SHORTEST_THROTTLE_HOLD: Duration = Duration::from_secs(1);
const THROTTLE_HOLD_JITTER: Duration = Duration::from_secs(1);

pub(crate) struct DeliveryProcessor {
    services: DeliveryServices,
    max_recipients_per_transaction: usize,
    sending_addresses: Arc<SendingAddresses>,
    bounce_addresses: Option<BounceAddresses>,
    remote: RemoteDelivery,
    interpreter: Interpreter,
    bounces: BounceReports,
    recorder: ResultRecorder,
}

impl DeliveryProcessor {
    pub(crate) fn new(
        services: DeliveryServices,
        options: &DeliveryOptions,
        sending_addresses: Arc<SendingAddresses>,
    ) -> Self {
        Self {
            sending_addresses,
            max_recipients_per_transaction: options.max_recipients_per_transaction,
            bounce_addresses: BounceAddresses::new(services.clone(), options.bounce_domain.as_deref()),
            remote: RemoteDelivery::new(services.clone(), options.clone()),
            interpreter: Interpreter::new(services.clone(), options.retries_full_mailboxes),
            bounces: BounceReports::new(services.clone(), options.clone()),
            recorder: ResultRecorder::new(services.clone()),
            services,
        }
    }

    pub(crate) async fn process(&self, group: &[ClaimedDelivery], abort: &AbortSignal) {
        let started = self.services.clock.monotonic();
        let mut span = tracing::start_attempt(&self.services.tracer, group);
        for transaction in group.chunks(self.max_recipients_per_transaction) {
            self.process_transaction(transaction, span.as_mut(), abort).await;
        }

        metrics::GROUP_DURATION.record(self.services.clock.elapsed_since(started).as_secs_f64());
    }

    pub(crate) async fn expire(&self, overdue: &[ClaimedDelivery]) {
        let results: Vec<_> = overdue.iter().map(|delivery| self.expired(delivery)).collect();
        self.bounces.report(&results).await;
        self.recorder.record(results, None).await;
    }

    fn expired<'d>(&self, delivery: &'d ClaimedDelivery) -> Settled<'d> {
        let ClaimedDelivery { attempt, last_error, .. } = delivery;
        let mut message = format!("delivery expired after {attempt} attempt(s)");
        if let Some(last_error) = last_error {
            message.push_str("; last error: ");
            message.push_str(last_error);
        }

        self.interpreter.without_sending(delivery, DeliveryOutcome::Expired, None, &message)
    }

    async fn process_transaction(&self, group: &[ClaimedDelivery], span: Option<&mut Span>, abort: &AbortSignal) {
        let Some(first) = group.first() else {
            return;
        };
        let results = match self.results_of(group, abort).await {
            Ok(results) => results,
            Err(error) => return self.give_back(group, &error).await,
        };
        let trace = |step: fmt::Arguments<'_>| {
            let ClaimedDelivery { message_id, recipient_domain, .. } = first;
            self.services.debug(|| format!("group {}/{recipient_domain}: {step}", ids::compact(*message_id)));
        };
        trace(format_args!("{} result(s), reporting bounces", results.len()));
        self.bounces.report(&results).await;
        trace(format_args!("recording"));
        self.recorder.record(results, span).await;
        trace(format_args!("recorded"));
    }

    async fn give_back(&self, group: &[ClaimedDelivery], error: &StorageError) {
        let Some(first) = group.first() else {
            return;
        };
        let message = format!("group for message {} failed before sending", ids::compact(first.message_id));
        self.services.log(LogLevel::Error, &message, Some(error));
        let everything: Vec<_> = group.iter().collect();
        let until = self.services.clock.now() + INTERNAL_ERROR_HOLD;
        let reason = "internal error while processing the delivery; it will be tried again";
        self.recorder.give_back(self.interpreter.back_in_queue(&everything, until, reason)).await;
    }

    async fn results_of<'d>(
        &self,
        group: &'d [ClaimedDelivery],
        abort: &AbortSignal,
    ) -> Result<Vec<Settled<'d>>, StorageError> {
        let now = self.services.clock.now();
        let mut results = Vec::with_capacity(group.len());
        let mut pending = Vec::with_capacity(group.len());
        for delivery in group {
            let without_sending = |outcome, message| self.interpreter.without_sending(delivery, outcome, None, message);
            if delivery.expires_at <= now {
                let message = "delivery lifetime exceeded before an attempt could be made";
                results.push(without_sending(DeliveryOutcome::Expired, message));
            } else if self.is_suppressed(delivery).await? {
                let message = "recipient is on the suppression list";
                results.push(without_sending(DeliveryOutcome::Suppressed, message));
            } else {
                pending.push(delivery);
            }
        }

        if let Some(first) = pending.first() {
            results.extend(self.attempt(first, &pending, abort).await?);
        }

        Ok(results)
    }

    async fn is_suppressed(&self, delivery: &ClaimedDelivery) -> Result<bool, StorageError> {
        let config = &self.services.storage.config;
        let reason = config.suppression_reason(delivery.tenant_id, delivery.recipient.as_str()).await?;
        let is_written_by_a_person = delivery.source == MessageSource::Mailbox;
        Ok(match reason {
            Some(SuppressionReason::Unsubscribe) => !is_written_by_a_person,
            reason => reason.is_some(),
        })
    }

    async fn attempt<'d>(
        &self,
        first: &ClaimedDelivery,
        pending: &[&'d ClaimedDelivery],
        abort: &AbortSignal,
    ) -> Result<Vec<Settled<'d>>, StorageError> {
        let Some(raw) = self.services.storage.queue.raw(first.message_id).await? else {
            let text = MESSAGE_GONE.joined_lines(" ");
            let failed = |delivery: &&'d ClaimedDelivery| {
                self.interpreter.without_sending(delivery, DeliveryOutcome::Failed, Some(&MESSAGE_GONE), &text)
            };
            return Ok(pending.iter().map(failed).collect());
        };
        let sending_domain = first.sending_domain.as_deref().unwrap_or_default();
        let signer = match self.services.dkim.signer_for(sending_domain).await {
            Ok(signer) => signer,
            Err(failure) => return Ok(self.held_for_dkim_key(sending_domain, pending, &failure)),
        };
        let sender = match &self.bounce_addresses {
            Some(bounce_addresses) => bounce_addresses.sender_for(first, self.services.clock.now()).await?,
            None => first.envelope_from.clone(),
        };
        if abort.is_requested() {
            return Ok(pending.iter().map(|delivery| self.interpreter.aborted(delivery, false)).collect());
        }

        let message = OutgoingMessage::new(OutgoingMessageParts {
            raw,
            signer,
            sender,
            is_byte_exact: first.source == MessageSource::Forward,
            has_utf8_headers: first.headers_utf8,
        });
        Ok(self.send_within_limits(first, pending, &message, abort).await)
    }

    async fn send_within_limits<'d>(
        &self,
        first: &ClaimedDelivery,
        pending: &[&'d ClaimedDelivery],
        message: &OutgoingMessage,
        abort: &AbortSignal,
    ) -> Vec<Settled<'d>> {
        let limits = &self.services.limits;
        let sending_domain = first.sending_domain.as_deref();
        let reserved_at = match limits.reserve(first.tenant_id, sending_domain, pending.len()) {
            SendingDecision::Allowed { reserved_at } => reserved_at,
            SendingDecision::Deferred { until, limit } => return self.held_by_limit(pending, until, limit.reason),
            SendingDecision::Rejected { limit } => {
                let until = self.services.clock.now() + REJECTED_BY_LIMIT_HOLD;
                return self.held_by_limit(pending, until, limit.reason);
            }
        };
        let release = |messages| limits.release(first.tenant_id, sending_domain, messages, reserved_at);
        let lease = match self.services.throttle.acquire(&first.recipient_domain) {
            Ok(lease) => lease,
            Err(throttled) => {
                release(pending.len());
                return self.held_by_throttle(pending, throttled);
            }
        };

        let recipients: Vec<_> = pending.iter().map(|delivery| delivery.recipient.clone()).collect();
        let recipient_domain = &first.recipient_domain;
        let consignment = Consignment {
            sending_domain,
            recipient_domain,
            recipients: &recipients,
            message,
            from: self.sending_addresses.of(first.tenant_id),
            abort,
        };
        let results = match self.remote.deliver(&consignment).await {
            Routed::Held { until, reason } => self.interpreter.held(pending, until, &reason),
            Routed::Attempted(attempted) => {
                let results = self.interpreter.settle(pending, &attempted);
                if let Some(signal) = signal_of(&attempted, &results) {
                    lease.report(signal);
                }

                results
            }
        };
        let undelivered = results.iter().filter(|settled| !settled.is_delivered()).count();
        if undelivered > 0 {
            release(undelivered);
        }

        results
    }

    fn held_for_dkim_key<'d>(
        &self,
        sending_domain: &str,
        pending: &[&'d ClaimedDelivery],
        failure: &DkimKeyUnavailable,
    ) -> Vec<Settled<'d>> {
        if !failure.was_known {
            metrics::DKIM_KEY_FAILURES.add(1);
            let message = format!(
                "DKIM key for {sending_domain} cannot be read; its mail is held until the key ring is repaired or \
                the key is replaced"
            );
            self.services.log(LogLevel::Error, &message, Some(failure));
        }

        let reason = format!("held: DKIM key for {sending_domain} cannot be read");
        self.interpreter.held(pending, self.services.next_try_after_unreadable_secret(), &reason)
    }

    fn held_by_limit<'d>(
        &self,
        pending: &[&'d ClaimedDelivery],
        until: OffsetDateTime,
        reason: &str,
    ) -> Vec<Settled<'d>> {
        self.interpreter.held(pending, until, &format!("held by sending limit: {reason}"))
    }

    fn held_by_throttle<'d>(&self, pending: &[&'d ClaimedDelivery], throttled: Throttled) -> Vec<Settled<'d>> {
        let Throttled { denial, retry_after } = throttled;
        let wait = retry_after.max(SHORTEST_THROTTLE_HOLD) + self.services.jitter.up_to(THROTTLE_HOLD_JITTER);
        let until = self.services.clock.now() + wait;
        self.interpreter.held(pending, until, &format!("held by destination throttle: {denial:?}"))
    }
}

fn signal_of(attempted: &Attempted, results: &[Settled<'_>]) -> Option<ThrottleSignal> {
    if attempted.is_aborted() {
        return None;
    }

    let is_throttled = || results.iter().any(|settled| settled.class == Some(DeliveryClass::TransientThrottle));
    Some(match attempted.result {
        RouteResult::Delivered => ThrottleSignal::Success,
        result if result.is_connect_failure() => ThrottleSignal::ConnectionFailure,
        _ if is_throttled() => ThrottleSignal::Throttled,
        _ => ThrottleSignal::Success,
    })
}
