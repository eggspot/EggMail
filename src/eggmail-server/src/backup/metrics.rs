use eggmail_core::metrics::{Counter, Description, Instrument};

pub static RUNS: Counter =
    Counter::labeled("mta.backup.runs", "{run}", "Backup runs by outcome (success, failed)", &["outcome"]);

pub(super) const LAST_SUCCESS: Description = Description {
    name: "mta.backup.last_success.timestamp",
    unit: "s",
    help: "Unix time of the newest successful backup",
    labels: &[],
};

pub static INSTRUMENTS: [Instrument; 1] = [Instrument::Counter(&RUNS)];
