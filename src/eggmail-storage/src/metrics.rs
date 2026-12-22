use eggmail_core::metrics::{Counter, Gauge, Histogram, Instrument};

pub static COMMIT_DURATION: Histogram = Histogram::of_seconds(
    "mta.storage.sqlite.commit.duration",
    "Duration of the commit of one SQLite writer transaction",
    &["file"],
);

pub static WRITER_BATCH_SIZE: Histogram = Histogram::of_counts(
    "mta.storage.sqlite.writer.batch.size",
    "{command}",
    "Commands per committed SQLite writer transaction",
    &["file"],
);

pub static WRITER_BATCH_FAILURES: Counter = Counter::labeled(
    "mta.storage.sqlite.writer.batch.failures",
    "{batch}",
    "SQLite writer transactions that failed and were replayed command by command",
    &["file"],
);

pub static WRITER_QUEUE_DEPTH: Gauge = Gauge::labeled(
    "mta.storage.sqlite.writer.queue.depth",
    "{command}",
    "Commands waiting for a SQLite writer (sqlite_writer_queue_depth)",
    &["file"],
);

pub static LOG_SIZE: Gauge = Gauge::labeled(
    "mta.storage.sqlite.wal.size",
    "By",
    "Size of the write-ahead log of a SQLite file",
    &["file"],
);

pub static SYNC_OFF: Gauge = Gauge::labeled(
    "mta.storage.sqlite.sync_off",
    "{file}",
    "1 for a SQLite file running with synchronous=OFF (process-kill safe, not power-loss safe), else 0 \
     (sqlite_sync_off)",
    &["file"],
);

pub static QUARANTINED: Gauge = Gauge::labeled(
    "mta.storage.sqlite.quarantined",
    "{file}",
    "1 for a SQLite file that failed its start-up integrity check and was moved aside when this process started \
     (a fresh empty file replaced it), else 0",
    &["file"],
);

pub static INSTRUMENTS: [Instrument; 7] = [
    Instrument::Histogram(&COMMIT_DURATION),
    Instrument::Histogram(&WRITER_BATCH_SIZE),
    Instrument::Counter(&WRITER_BATCH_FAILURES),
    Instrument::Gauge(&WRITER_QUEUE_DEPTH),
    Instrument::Gauge(&LOG_SIZE),
    Instrument::Gauge(&SYNC_OFF),
    Instrument::Gauge(&QUARANTINED),
];
