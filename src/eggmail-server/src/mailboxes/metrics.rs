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

pub static HELD: Counter = Counter::labeled(
    "mta.mailboxes.held",
    "{message}",
    "Messages put into quarantine by reason (virus, dangerous_file, company_rule, moderation)",
    &["reason"],
);

pub static PUSHED: Counter = Counter::labeled(
    "mta.mailboxes.browser_notifications",
    "{notification}",
    "Notifications about new mail for browsers by outcome (sent, refused, failed, gone, dropped)",
    &["outcome"],
);

pub static INSTRUMENTS: [Instrument; 5] = [
    Instrument::Counter(&RECEIVED),
    Instrument::Counter(&SENT),
    Instrument::Counter(&NOTICES),
    Instrument::Counter(&HELD),
    Instrument::Counter(&PUSHED),
];
