use eggmail_core::metrics::{Counter, Description, Instrument};

pub static MOVED: Counter = Counter::labeled(
    "mta.objects.moved",
    "{object}",
    "Message bodies moved from the database to the object storage by kind (retained, inbound, mail)",
    &["kind"],
);
pub static KEPT_IN_DATABASE: Counter = Counter::new(
    "mta.objects.kept_in_database",
    "{message}",
    "Mailbox messages stored in the database at first because the object storage did not take them in time",
);
pub static DELETED: Counter =
    Counter::new("mta.objects.deleted", "{object}", "Objects deleted because nothing uses them any more");
pub static CACHE_READS: Counter = Counter::labeled(
    "mta.objects.cache.reads",
    "{read}",
    "Message bodies looked up in the disk cache by result (hit, miss)",
    &["result"],
);

pub(super) const CACHE_SIZE: Description = Description {
    name: "mta.objects.cache.size",
    unit: "By",
    help: "Size of the disk cache of message bodies",
    labels: &[],
};

pub static INSTRUMENTS: [Instrument; 4] = [
    Instrument::Counter(&MOVED),
    Instrument::Counter(&KEPT_IN_DATABASE),
    Instrument::Counter(&DELETED),
    Instrument::Counter(&CACHE_READS),
];
