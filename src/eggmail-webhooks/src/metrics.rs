use eggmail_core::metrics::{Counter, Histogram, Instrument};

pub static DELIVERIES: Counter = Counter::labeled(
    "mta.webhooks.deliveries",
    "{attempt}",
    "Webhook delivery attempts by outcome (delivered, retry, failed)",
    &["outcome"],
);
pub static FAILURES: Counter =
    Counter::labeled("mta.webhooks.failures", "{attempt}", "Failed webhook attempts by reason", &["reason"]);
pub static DELIVERY_DURATION: Histogram =
    Histogram::of_seconds("mta.webhooks.delivery.duration", "Duration of one webhook HTTP call", &[]);
pub static ENDPOINTS_DISABLED: Counter =
    Counter::new("mta.webhooks.endpoints.disabled", "{endpoint}", "Webhook endpoints disabled automatically");
pub static CLAIMED: Counter =
    Counter::new("mta.webhooks.claimed", "{event}", "Webhook outbox items claimed for delivery");

pub static INSTRUMENTS: [Instrument; 5] = [
    Instrument::Counter(&DELIVERIES),
    Instrument::Counter(&FAILURES),
    Instrument::Histogram(&DELIVERY_DURATION),
    Instrument::Counter(&ENDPOINTS_DISABLED),
    Instrument::Counter(&CLAIMED),
];
