use eggmail_core::metrics::{Counter, Instrument};

pub static HELD: Counter = Counter::new(
    "mta.gateway.held",
    "{message}",
    "Messages accepted for linked servers, one per address and server",
);
pub static HANDED_OVER: Counter = Counter::labeled(
    "mta.gateway.handed_over",
    "{message}",
    "Messages a linked server answered for, by outcome (stored, later, undeliverable)",
    &["outcome"],
);
pub static GIVEN_UP: Counter = Counter::labeled(
    "mta.gateway.given_up",
    "{message}",
    "Held messages no linked server fetched, by reason (expired, link_ended)",
    &["reason"],
);

pub static INSTRUMENTS: [Instrument; 3] =
    [Instrument::Counter(&HELD), Instrument::Counter(&HANDED_OVER), Instrument::Counter(&GIVEN_UP)];
