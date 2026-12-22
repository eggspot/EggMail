use eggmail_core::metrics::{Counter, Histogram, Instrument};
use eggmail_storage::records::DeliveryOutcome;

pub static ATTEMPTS: Counter =
    Counter::labeled("mta.delivery.attempts", "{recipient}", "Delivery attempts by outcome", &["outcome"]);
pub static GROUP_DURATION: Histogram =
    Histogram::of_seconds("mta.delivery.group.duration", "Duration of one delivery group", &[]);
pub static HELD: Counter = Counter::new(
    "mta.delivery.held",
    "{recipient}",
    "Deliveries held locally: sending limits, destination throttle, a DKIM key that cannot be read",
);
pub static DKIM_KEY_FAILURES: Counter = Counter::new(
    "mta.delivery.dkim.key.failures",
    "{load}",
    "DKIM keys that could not be read; their mail is held",
);
pub static CLAIMED: Counter =
    Counter::new("mta.delivery.claimed", "{recipient}", "Deliveries claimed from the queue");
pub static BOUNCES_GENERATED: Counter =
    Counter::new("mta.delivery.bounces.generated", "{message}", "Bounce messages generated");
pub static CLAIM_DURATION: Histogram =
    Histogram::of_seconds("mta.delivery.claim.duration", "Duration of one queue claim", &["result"]);
pub static RECORD_DURATION: Histogram = Histogram::of_seconds(
    "mta.delivery.record.duration",
    "Duration of storing the results of one delivery transaction",
    &[],
);
pub static QUEUE_SAMPLE_FAILURES: Counter = Counter::new(
    "mta.delivery.queue.sample.failures",
    "{sample}",
    "Queue samples that failed (storage unavailable)",
);

pub static INSTRUMENTS: [Instrument; 9] = [
    Instrument::Counter(&ATTEMPTS),
    Instrument::Histogram(&GROUP_DURATION),
    Instrument::Counter(&HELD),
    Instrument::Counter(&DKIM_KEY_FAILURES),
    Instrument::Counter(&CLAIMED),
    Instrument::Counter(&BOUNCES_GENERATED),
    Instrument::Histogram(&CLAIM_DURATION),
    Instrument::Histogram(&RECORD_DURATION),
    Instrument::Counter(&QUEUE_SAMPLE_FAILURES),
];

pub(crate) fn outcome_name(outcome: DeliveryOutcome) -> &'static str {
    match outcome {
        DeliveryOutcome::Delivered => "delivered",
        DeliveryOutcome::Deferred { .. } | DeliveryOutcome::Held { .. } => "deferred",
        DeliveryOutcome::Failed => "failed",
        DeliveryOutcome::Expired => "expired",
        DeliveryOutcome::Suppressed => "suppressed",
        DeliveryOutcome::Cancelled => "cancelled",
        DeliveryOutcome::AbortedBySwitch => "abortedbyswitch",
    }
}
