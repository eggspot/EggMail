use eggmail_core::metrics::{Counter, Instrument};

pub static TOOL_CALLS: Counter = Counter::labeled(
    "mta.agents.tool_calls",
    "{call}",
    "Calls of AI connections by tool and outcome (done, refused, failed)",
    &["tool", "outcome"],
);
pub static TOKENS: Counter = Counter::labeled(
    "mta.agents.tokens",
    "{token}",
    "Access tokens asked for by AI connections by outcome (issued, refused, reused)",
    &["outcome"],
);

pub static INSTRUMENTS: [Instrument; 2] = [Instrument::Counter(&TOOL_CALLS), Instrument::Counter(&TOKENS)];
