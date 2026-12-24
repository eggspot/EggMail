use std::collections::BTreeSet;
use std::sync::Arc;

use time::OffsetDateTime;
use uuid::Uuid;

use crate::records::{CancelResult, CancelledDelivery, DeliveryAttempt, DeliveryOutcome, WebhookEventDraft};

pub const CANCELLED: &str = "Cancelled before delivery.";
pub const CANCELLED_WITH_UNKNOWN_OUTCOME: &str = "Cancelled while the outcome of an earlier delivery attempt was \
                                                  unknown; the message may already have been sent.";

pub type CancelEvents = Arc<dyn Fn(&CancelledDelivery) -> Option<WebhookEventDraft> + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CancelHold {
    None,
    Leased,
    TransferHeld,
}

#[derive(Debug, Clone, PartialEq)]
pub struct WaitingDelivery {
    pub delivery_id: Uuid,
    pub recipient: String,
    pub envelope_from: String,
    pub attempt: i64,
    pub possible_duplicate: bool,
    pub hold: CancelHold,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CancelPlan {
    pub cancel: Vec<WaitingDelivery>,
    pub in_flight: Vec<String>,
    pub transfer_held: Vec<String>,
    pub not_waiting: Vec<String>,
    pub waiting: usize,
}

impl CancelPlan {
    pub fn new(mut waiting: Vec<WaitingDelivery>, requested: Option<&[String]>) -> Self {
        let wanted: Option<BTreeSet<(String, String)>> = requested.map(|recipients| {
            recipients.iter().map(|recipient| (recipient.trim().to_lowercase(), recipient.trim().to_owned())).collect()
        });
        let mut plan = Self { waiting: waiting.len(), ..Self::default() };
        let mut found = BTreeSet::new();
        waiting.sort_by_cached_key(|delivery| (delivery.recipient.to_lowercase(), delivery.delivery_id));
        for delivery in waiting {
            let key = delivery.recipient.to_lowercase();
            if wanted.as_ref().is_some_and(|wanted| !wanted.iter().any(|(recipient, _)| *recipient == key)) {
                continue;
            }

            found.insert(key);
            match delivery.hold {
                CancelHold::None => plan.cancel.push(delivery),
                CancelHold::TransferHeld => plan.transfer_held.push(delivery.recipient),
                CancelHold::Leased => plan.in_flight.push(delivery.recipient),
            }
        }

        let mut missing: Vec<(String, String)> =
            wanted.into_iter().flatten().filter(|(recipient, _)| !found.contains(recipient)).collect();
        missing.dedup_by(|later, earlier| later.0 == earlier.0);
        plan.not_waiting = missing.into_iter().map(|(_, text)| text).collect();
        plan
    }

    pub fn into_result(self) -> CancelResult {
        CancelResult {
            cancelled: self.cancel.into_iter().map(|delivery| delivery.recipient).collect(),
            in_flight: self.in_flight,
            transfer_held: self.transfer_held,
            not_waiting: self.not_waiting,
            waiting: self.waiting,
        }
    }
}

impl WaitingDelivery {
    pub fn cancellation(
        &self,
        message_id: Uuid,
        tenant_id: Uuid,
        at: OffsetDateTime,
        events: Option<&CancelEvents>,
    ) -> DeliveryAttempt {
        let event = events.and_then(|event_of| {
            event_of(&CancelledDelivery {
                delivery_id: self.delivery_id,
                message_id,
                tenant_id,
                envelope_from: self.envelope_from.clone(),
                recipient: self.recipient.clone(),
                attempt: self.attempt,
                possible_duplicate: self.possible_duplicate,
                at,
            })
        });
        let message = if self.possible_duplicate { CANCELLED_WITH_UNKNOWN_OUTCOME } else { CANCELLED };
        DeliveryAttempt {
            message: Some(message.to_owned()),
            possible_duplicate: self.possible_duplicate,
            webhook_events: event.into_iter().collect(),
            ..DeliveryAttempt::new(self.delivery_id, DeliveryOutcome::Cancelled, at)
        }
    }
}
