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

pub static COMMAND_DURATION: Histogram = Histogram::of_seconds(
    "mta.storage.postgres.command.duration",
    "Duration of one PostgreSQL round trip (one command, or several sent together)",
    &[],
);

pub static COMMAND_FAILURES: Counter = Counter::new(
    "mta.storage.postgres.command.failures",
    "{command}",
    "PostgreSQL round trips that failed, conflicts and retried deadlocks included",
);

pub static POOL_CONNECTIONS: Gauge = Gauge::labeled(
    "mta.storage.postgres.pool.connections",
    "{connection}",
    "Open PostgreSQL connections by pool and state (used, idle)",
    &["pool", "state"],
);

pub static POOL_MAX_CONNECTIONS: Gauge = Gauge::labeled(
    "mta.storage.postgres.pool.max_connections",
    "{connection}",
    "Most PostgreSQL connections a pool may open",
    &["pool"],
);

pub static POOL_WAITING: Gauge = Gauge::labeled(
    "mta.storage.postgres.pool.waiting",
    "{request}",
    "Requests waiting for a free PostgreSQL connection; above 0 for long means the pool is too small",
    &["pool"],
);

pub static POOL_TIMEOUTS: Counter = Counter::labeled(
    "mta.storage.postgres.pool.timeouts",
    "{request}",
    "Requests that gave up waiting for a PostgreSQL connection",
    &["pool"],
);

pub static INSTRUMENTS: [Instrument; 13] = [
    Instrument::Histogram(&COMMAND_DURATION),
    Instrument::Counter(&COMMAND_FAILURES),
    Instrument::Gauge(&POOL_CONNECTIONS),
    Instrument::Gauge(&POOL_MAX_CONNECTIONS),
    Instrument::Gauge(&POOL_WAITING),
    Instrument::Counter(&POOL_TIMEOUTS),
    Instrument::Histogram(&COMMIT_DURATION),
    Instrument::Histogram(&WRITER_BATCH_SIZE),
    Instrument::Counter(&WRITER_BATCH_FAILURES),
    Instrument::Gauge(&WRITER_QUEUE_DEPTH),
    Instrument::Gauge(&LOG_SIZE),
    Instrument::Gauge(&SYNC_OFF),
    Instrument::Gauge(&QUARANTINED),
];
