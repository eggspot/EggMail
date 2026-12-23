use time::OffsetDateTime;
use uuid::Uuid;

use super::event_ids;
use crate::instants;
use crate::records::{
    DeliveryAttempt, DeliveryOutcome, MessageEvent, MessageEventType, MessageSource, RecentEvent, StatCounter,
    SuppressionReason,
};

#[derive(Debug, Clone, PartialEq)]
pub struct QueuedDelivery {
    pub delivery_id: Uuid,
    pub message_id: Uuid,
    pub tenant_id: Uuid,
    pub recipient: String,
    pub recipient_domain: String,
    pub sending_domain: Option<String>,
    pub source: MessageSource,
    pub attempt: i64,
    pub possible_duplicate: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum QueueChange {
    Complete,
    Reschedule { due_at: OffsetDateTime, last_error: Option<String> },
    Hold { due_at: OffsetDateTime, last_error: Option<String> },
    Requeue,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AttemptPlan {
    pub queue_change: QueueChange,
    pub delivered: bool,
    pub failed: bool,
    pub marks_possible_duplicate: bool,
    pub events: Vec<MessageEvent>,
    pub counters: Vec<StatCounter>,
    pub recent_events: Vec<RecentEvent>,
}

impl AttemptPlan {
    pub fn new(attempt: &DeliveryAttempt, delivery: &QueuedDelivery) -> Self {
        let queue_change = queue_change_of(attempt);
        if matches!(queue_change, QueueChange::Hold { .. }) {
            return Self::without_attempt(queue_change);
        }

        let (primary, counter) = result_of(attempt.outcome);
        let mut event_types = vec![primary];
        let mut counters: Vec<StatCounter> = counter.into_iter().collect();
        if attempt.suppress == Some(SuppressionReason::Complaint) {
            event_types.push(MessageEventType::Complained);
            counters.push(StatCounter::Complained);
        }

        let possible_duplicate = attempt.possible_duplicate || delivery.possible_duplicate;
        if possible_duplicate {
            event_types.push(MessageEventType::PossibleDuplicate);
        }

        let at = instants::normalize(attempt.at);
        let is_final = queue_change == QueueChange::Complete;
        Self {
            queue_change,
            delivered: attempt.outcome == DeliveryOutcome::Delivered,
            failed: attempt.outcome == DeliveryOutcome::Failed,
            marks_possible_duplicate: possible_duplicate && !is_final,
            events: event_types.iter().map(|event_type| event_of(attempt, delivery, *event_type, at)).collect(),
            counters,
            recent_events: event_types.iter().map(|event_type| recent_of(attempt, delivery, *event_type, at)).collect(),
        }
    }

    pub fn is_final(&self) -> bool {
        self.queue_change == QueueChange::Complete
    }

    pub fn counts_as_attempt(&self) -> bool {
        !matches!(self.queue_change, QueueChange::Hold { .. })
    }

    fn without_attempt(queue_change: QueueChange) -> Self {
        Self {
            queue_change,
            delivered: false,
            failed: false,
            marks_possible_duplicate: false,
            events: Vec::new(),
            counters: Vec::new(),
            recent_events: Vec::new(),
        }
    }
}

pub fn describe_error(attempt: &DeliveryAttempt) -> Option<String> {
    join_present([
        attempt.smtp_code.map(|code| code.to_string()),
        attempt.enhanced_code.clone(),
        attempt.message.clone(),
    ])
}

fn queue_change_of(attempt: &DeliveryAttempt) -> QueueChange {
    match attempt.outcome {
        DeliveryOutcome::Deferred { next_attempt_at } => QueueChange::Reschedule {
            due_at: instants::normalize(next_attempt_at),
            last_error: describe_error(attempt),
        },
        DeliveryOutcome::Held { next_attempt_at } => {
            QueueChange::Hold { due_at: instants::normalize(next_attempt_at), last_error: describe_error(attempt) }
        }
        DeliveryOutcome::AbortedBySwitch => QueueChange::Requeue,
        DeliveryOutcome::Delivered
        | DeliveryOutcome::Failed
        | DeliveryOutcome::Expired
        | DeliveryOutcome::Suppressed
        | DeliveryOutcome::Cancelled => QueueChange::Complete,
    }
}

fn result_of(outcome: DeliveryOutcome) -> (MessageEventType, Option<StatCounter>) {
    match outcome {
        DeliveryOutcome::Delivered => (MessageEventType::Delivered, Some(StatCounter::Delivered)),
        DeliveryOutcome::Deferred { .. } | DeliveryOutcome::Held { .. } => {
            (MessageEventType::Deferred, Some(StatCounter::Deferred))
        }
        DeliveryOutcome::Failed => (MessageEventType::Bounced, Some(StatCounter::HardBounce)),
        DeliveryOutcome::Expired => (MessageEventType::Expired, Some(StatCounter::Expired)),
        DeliveryOutcome::Suppressed => (MessageEventType::Suppressed, Some(StatCounter::Suppressed)),
        DeliveryOutcome::Cancelled => (MessageEventType::Cancelled, None),
        DeliveryOutcome::AbortedBySwitch => (MessageEventType::AbortedBySwitch, None),
    }
}

fn event_of(
    attempt: &DeliveryAttempt,
    delivery: &QueuedDelivery,
    event_type: MessageEventType,
    at: OffsetDateTime,
) -> MessageEvent {
    MessageEvent {
        event_id: event_ids::next(at),
        message_id: delivery.message_id,
        delivery_id: Some(delivery.delivery_id),
        tenant_id: delivery.tenant_id,
        event_type,
        at,
        recipient: Some(delivery.recipient.clone()),
        smtp_code: attempt.smtp_code,
        enhanced_code: attempt.enhanced_code.clone(),
        message: attempt.message.clone(),
        mx_host: attempt.mx_host.clone(),
        route: attempt.route.clone(),
        tls: attempt.tls.clone(),
    }
}

fn recent_of(
    attempt: &DeliveryAttempt,
    delivery: &QueuedDelivery,
    event_type: MessageEventType,
    at: OffsetDateTime,
) -> RecentEvent {
    RecentEvent {
        at,
        tenant_id: delivery.tenant_id,
        event_type: event_type.name().to_owned(),
        recipient_domain: delivery.recipient_domain.clone(),
        detail: join_present([attempt.smtp_code.map(|code| code.to_string()), attempt.enhanced_code.clone()]),
    }
}

fn join_present<const N: usize>(parts: [Option<String>; N]) -> Option<String> {
    let present: Vec<String> = parts.into_iter().flatten().filter(|part| !part.is_empty()).collect();
    (!present.is_empty()).then(|| present.join(" "))
}
