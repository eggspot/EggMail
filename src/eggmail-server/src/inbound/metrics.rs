use std::sync::Arc;

use eggmail_core::metrics::{Counter, Description, Gauge, Histogram, Instrument};
use eggmail_observability::metric_catalog::{Number, ObservedMetric, labeled, single};

use super::configuration::InboundConfiguration;
use super::rate_limiter::InboundRateLimiter;

pub static RECIPIENTS: Counter = Counter::labeled(
    "mta.inbound.recipients",
    "{recipient}",
    "Recipients of the inbound listener by outcome",
    &["outcome"],
);

pub static MESSAGES: Counter =
    Counter::labeled("mta.inbound.messages", "{message}", "Inbound messages by outcome", &["outcome"]);

pub static BYTES: Counter = Counter::new(
    "mta.inbound.bytes",
    "By",
    "Bytes of inbound messages accepted (one copy per message, not per recipient)",
);

pub static AUTHENTICATION: Counter = Counter::labeled(
    "mta.inbound.auth",
    "{result}",
    "Verification results of inbound messages by mechanism and result",
    &["mechanism", "result"],
);

pub static VERIFICATION_DURATION: Histogram = Histogram::of_seconds(
    "mta.inbound.verification.duration",
    "Time the verification of one inbound message took (SPF, DKIM, DMARC and ARC together)",
    &[],
);

pub static BLOCKLIST_LOOKUPS: Counter =
    Counter::labeled("mta.inbound.dnsbl", "{lookup}", "Blocklist lookups by result", &["result"]);

pub static VERIFICATION_SLOTS_IN_USE: Gauge =
    Gauge::new("mta.inbound.verification.slots.in_use", "{slot}", "Verification slots in use");

pub static LIMITER_EVICTIONS: Counter = Counter::labeled(
    "mta.inbound.limiter.evictions",
    "{entry}",
    "Entries a rate limiter dropped to stay within its size, by limiter (domain, remote)",
    &["limiter"],
);

pub static TRANSACTIONS_REFUSED: Counter = Counter::labeled(
    "mta.inbound.transactions.refused",
    "{transaction}",
    "Inbound transactions refused as a whole, by reason",
    &["reason"],
);

pub static INSTRUMENTS: [Instrument; 9] = [
    Instrument::Counter(&RECIPIENTS),
    Instrument::Counter(&MESSAGES),
    Instrument::Counter(&BYTES),
    Instrument::Counter(&AUTHENTICATION),
    Instrument::Histogram(&VERIFICATION_DURATION),
    Instrument::Counter(&BLOCKLIST_LOOKUPS),
    Instrument::Gauge(&VERIFICATION_SLOTS_IN_USE),
    Instrument::Counter(&LIMITER_EVICTIONS),
    Instrument::Counter(&TRANSACTIONS_REFUSED),
];

const CONFIGURATION_AGE: Description = Description {
    name: "mta.inbound.config.age",
    unit: "s",
    help: "Age of the receive path's cached configuration; alert when it keeps growing (the refresh has stopped)",
    labels: &[],
};

const LIMITER_ENTRIES: Description = Description {
    name: "mta.inbound.limiter.entries",
    unit: "{entry}",
    help: "Entries held by each rate limiter, by limiter (domain, remote)",
    labels: &["limiter"],
};

pub fn observed(
    configuration: &Arc<InboundConfiguration>,
    rate_limiter: &Arc<InboundRateLimiter>,
) -> [ObservedMetric; 2] {
    let configuration = Arc::clone(configuration);
    let rate_limiter = Arc::clone(rate_limiter);
    [
        ObservedMetric::gauge(CONFIGURATION_AGE, move || {
            configuration.age().map(|age| single(Number::Decimal(age.as_secs_f64()))).unwrap_or_default()
        }),
        ObservedMetric::gauge(LIMITER_ENTRIES, move || {
            let entries = [("domain", rate_limiter.domain_entries()), ("remote", rate_limiter.remote_entries())];
            entries.map(|(limiter, count)| labeled(limiter, Number::Integer(count as i64))).into()
        }),
    ]
}
