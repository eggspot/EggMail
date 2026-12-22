use std::sync::Arc;

use eggmail_core::metrics::{Counter, Description, Histogram, Instrument};
use eggmail_observability::metric_catalog::{Number, ObservedMetric, labeled};

use super::runner::ActionRunner;

pub static ATTEMPTS: Counter = Counter::labeled(
    "mta.inbound.actions",
    "{attempt}",
    "Inbound route action attempts by kind and outcome (done, retry, failed)",
    &["kind", "outcome"],
);

pub static DURATION: Histogram = Histogram::of_seconds(
    "mta.inbound.action.duration",
    "Duration of one inbound route action attempt, by kind",
    &["kind"],
);

pub static FORWARD_LOOPS: Counter = Counter::new(
    "mta.inbound.forward.loops",
    "{message}",
    "Inbound forwards refused by the signed hop marker (loop_detected)",
);

pub static FORWARDS_REFUSED: Counter = Counter::labeled(
    "mta.inbound.forward.refused",
    "{message}",
    "Inbound forwards not queued, by reason",
    &["reason"],
);

pub static INSTRUMENTS: [Instrument; 4] = [
    Instrument::Counter(&ATTEMPTS),
    Instrument::Histogram(&DURATION),
    Instrument::Counter(&FORWARD_LOOPS),
    Instrument::Counter(&FORWARDS_REFUSED),
];

const STATES: Description = Description {
    name: "mta.inbound.actions",
    unit: "{action}",
    help: "Inbound route actions waiting (pending) and given up (failed), sampled in the background",
    labels: &["state"],
};

pub fn observed(runner: &Arc<ActionRunner>) -> ObservedMetric {
    let runner = Arc::clone(runner);
    ObservedMetric::gauge(STATES, move || {
        runner.counts().into_iter().map(|(state, count)| labeled(state.name(), Number::Integer(count))).collect()
    })
}
