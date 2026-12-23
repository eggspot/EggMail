use eggmail_core::metrics::{Counter, Instrument};

pub static RECEIVED: Counter = Counter::labeled(
    "mta.mailboxes.received",
    "{message}",
    "Messages put into mailboxes, one per mailbox, by folder (inbox, spam)",
    &["folder"],
);
pub static SENT: Counter = Counter::labeled(
    "mta.mailboxes.sent",
    "{message}",
    "Messages mailbox owners sent by outcome (queued, duplicate, refused, failed)",
    &["outcome"],
);
pub static NOTICES: Counter = Counter::new(
    "mta.mailboxes.undelivered_notices",
    "{message}",
    "Notices about undelivered mail put into the mailboxes it was sent from",
);

pub static INSTRUMENTS: [Instrument; 3] =
    [Instrument::Counter(&RECEIVED), Instrument::Counter(&SENT), Instrument::Counter(&NOTICES)];
