use eggmail_core::metrics::{Counter, Instrument};

pub static EXPORT_FAILURES: Counter = Counter::labeled(
    "mta.telemetry.export.failures",
    "{request}",
    "OTLP requests the collector did not take, by signal (logs, metrics, traces)",
    &["signal"],
);

pub static DROPPED: Counter = Counter::labeled(
    "mta.telemetry.dropped",
    "{record}",
    "Spans and log records dropped because the OTLP collector could not keep up, by signal (logs, traces)",
    &["signal"],
);

pub static INSTRUMENTS: [Instrument; 2] = [Instrument::Counter(&EXPORT_FAILURES), Instrument::Counter(&DROPPED)];
