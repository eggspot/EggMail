use eggmail_core::metrics::{Counter, Instrument};

pub static REPORTS_IGNORED: Counter = Counter::labeled(
    "mta.bounce.reports.ignored",
    "{report}",
    "Bounce and complaint reports that arrived under a valid bounce address and were not acted on, by kind and reason",
    &["kind", "reason"],
);

pub static INSTRUMENTS: [Instrument; 1] = [Instrument::Counter(&REPORTS_IGNORED)];
