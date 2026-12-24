use eggmail_core::metrics::{Counter, Instrument};

pub static MESSAGES: Counter = Counter::labeled(
    "mta.imports.messages",
    "{message}",
    "Messages of imported mail accounts and files by outcome (copied, skipped, left_out, too_large, unreadable)",
    &["outcome"],
);
pub static FINISHED: Counter = Counter::labeled(
    "mta.imports.finished",
    "{import}",
    "Imports that ended by source (imap, microsoft, file) and outcome (completed, failed)",
    &["source", "outcome"],
);

pub static INSTRUMENTS: [Instrument; 2] = [Instrument::Counter(&MESSAGES), Instrument::Counter(&FINISHED)];
