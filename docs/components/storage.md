# Storage (`eggmail-storage`, `eggmail-objects`)

One storage for everything, on **SQLite** or **PostgreSQL**. Both behave the same (decision E): the same SQL statements run on both, apart from claiming, locking, full-text search, partitions and upkeep (decision 136, no ORM). Message bodies can also lie in an S3-compatible bucket (decision 119).

| Module | Contents |
|---|---|
| `engine` | sessions, values, rows and transactions for both databases |
| `sqlite`, `postgres` | files, writer threads and readers; pools, roles, partitions and migration |
| `schema` | the tables, and one initial script per database |
| `records`, `rules` | the types, and the decisions both databases share: what an attempt changes, what a cancel may take, which route matches |
| `stores` | the calls the server makes, by subject |
| `transfer` | what a [storage switch](switch.md) reads and writes |

## Parts

On SQLite every part is a file of its own; on PostgreSQL all are in one database.

| Part | File | Holds |
|---|---|---|
| Configuration | `config.db` | tenants, users, sessions, keys, domains, routes, certificates, mailboxes and who may use them, app passwords, AI connections, linked servers, imports, usage, leases |
| Queue | `queue.db` | deliveries, queued messages, webhooks to send, idempotency keys, mail received for routes |
| Statistics | `stats.db` | counters per hour and day, recent events, webhook attempts |
| History | `history.db`, only with `History:Mode=Full` | sent messages, recipients, events, content |
| Mail | `mail.db` | folders, messages and bodies of mailboxes, search, contacts, drafts' attachments, approvals, what AI programs did |

There are no foreign keys: references are loose, so imports and partial restores never depend on order. Secrets are stored encrypted ([security.md](../security.md)). Ids are UUIDv7, so their order is time, and the day of a history row is part of its key.

There is one clean schema, version 1. A file or database with a newer version is refused.

## SQLite

**Files.** WAL mode; `Sqlite:SyncMode` decides when the disk is asked to write: `Off` (default) survives a crash of the process, not a loss of power, which can also damage a file; `Normal` cannot damage it but can lose the last moments; `Full` keeps every acknowledged message. Configuration is always `Full` unless changed. `Sqlite:QueuePersistence=Memory` keeps the queue only in memory, on request.

**Start.** Every file is checked. A damaged one is moved to `quarantine/` with its log, never deleted, an empty one takes its place, and health says so. Leases are cleared, because a data directory belongs to one process, which a lock file enforces.

**Writing.** One thread per file takes up to 512 waiting changes into one transaction. A caller gets its answer after the commit. If one change of a batch fails, the batch is undone and each is done again on its own, so only the faulty one fails. When the queue of changes is full, callers wait. A full disk answers `452 4.3.1` to SMTP and `503` to the API; mail resumes by itself when there is room.

**Reading** never waits for writing.

**Between files.** Each file is atomic, the set is not. The order is chosen so that a crash can only cost history, never mail:

| Steps | A crash between them |
|---|---|
| suppress the address, then finish the delivery | it is delivered again and bounces again |
| mark the message as kept, copy it to the history, delete it from the queue | a copy stays until the next upkeep finishes it |
| queue the message, then write its history | delivered normally, without a history entry |
| store the result, then its history and counters | the queue is right, an event or a count can be missing |

## PostgreSQL

**Version** 15 or later.

**Roles.** With only one connection string it does everything, and health warns. With two, the owner migrates and makes partitions, and the running server can only read and change rows. A third, read-only one serves the dashboard's searches with time limits. TLS to the database checks the certificate as `sslmode` says.

**Transactions.** Accepting a message, recording a result and everything that follows from it are one transaction each: no windows between queue, history and webhooks. Statistics are the exception; they are written every 10 seconds, so a crash loses at most that.

**Claims** use `FOR UPDATE SKIP LOCKED`, so any number of replicas take different work without waiting.

**History** is partitioned by day. Partitions are made 7 days ahead, by a plain table that is then attached, because creating one in place would block writers. Expired days are detached and dropped as a whole. A missing partition is made on demand and the write is tried again.

**Upkeep** runs on one replica at a time, under an advisory lock.

**Outages.** Any lost connection answers "try again" to senders and clients, and the server goes on by itself when the database is back.

**Migration** runs at the start as the owner, or never (`Mail:Database:Migrate=Never`) and by hand with `mta migrate-db`. It is one idempotent script under a lock, so replicas that start together wait for each other.

## What both do

**A result of a delivery:**

| Result | Queue | Event | Counter |
|---|---|---|---|
| delivered | removed | delivered | delivered |
| try later | new time | deferred | deferred |
| held (limits, throttle) | new time | none | none |
| failed | removed | bounced | hard bounce |
| expired, suppressed, cancelled | removed | the same | expired, suppressed, none |
| stopped by a switch | unchanged | noted | none |

The last recipient frees the stored message. Webhook events are written in the same transaction, to the enabled endpoints that asked for them. Recording a result for a delivery that is gone does nothing.

**Statistics.** Counters are added in memory and written every 10 seconds. Recipient domains beyond the largest of each hour count as `other`; within an hour this is approximate. A day is summed up an hour after it ends.

**Upkeep.** Expired history, content, received mail, statistics, webhooks and keys are removed in small steps; then folders' discarded mail, unused bodies and objects.

**Several replicas** (PostgreSQL) share who is alive, what remote servers told them, and failed logins, through small tables timed by the database's clock ([policy.md](policy.md#replicas)).

## Mailboxes

Every change of a mailbox gets the next number of that mailbox. IMAP, the webmail and apps ask "what changed since", so none of them reads a folder again. What was removed is remembered for `Mail:RemovalDays`. A message is stored once however many folders hold it, folders keep their counts, and used space counts copies in full. Search covers subject, people and text, on SQLite with its full-text index and on PostgreSQL with its own.

## Bodies in a bucket

With `ObjectStorage:*` ([operations.md](../operations.md)) the bodies of mailbox, received and kept sent mail are moved to the bucket. `eggmail-objects` is the client: request signing, listing, and sealing with AES-256-GCM before anything leaves the server.

A row is written before its object is relied on, and an object is deleted only `Mail:ObjectDeleteDelayDays` after nothing uses it, so a restored database still finds its mail. If the bucket fails, new bodies stay in the database and move later. Objects nobody knows are found and removed by a daily look. The queue itself never depends on the bucket.

## Backups

SQLite: `Backup:*` makes a consistent copy of every file while the server runs; an unfinished copy never has the name of a finished one. PostgreSQL: use `pg_dump` or your provider's backups. Keep the key ring's certificate or key with either ([operations.md](../operations.md)).

## Tests

One suite runs every rule on SQLite in memory, on SQLite files and on PostgreSQL, and one test plays the same story on all of them and compares every answer. In addition: a process killed in the middle of its work, a disk that is full, damaged files, PostgreSQL that goes away, several replicas, missing partitions, and an accelerated clock that runs retention over virtual months. Speed is in [benchmarks.md](../benchmarks.md).

## Known gaps

- Loss of power is not tested; what is said about it comes from SQLite's documentation.
- The search of the *history* looks through the subjects of the chosen range, without an index. Mailboxes have one.
- PostgreSQL behind a connection pooler, with a real failover or at a managed service has not been tried.
- Making and dropping partitions needs the owner's connection while the server runs.
