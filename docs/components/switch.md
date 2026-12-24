# Switching the storage (`eggmail-storage-portability`)

Moves an installation from SQLite to PostgreSQL or back, when the owner asks for it, never by itself ([design §4.6](../design.md#46-switching-backends-manual-and-symmetric), decisions 14 and 144). What to do as an operator is in [operations.md](../operations.md).

| Part | Where |
|---|---|
| Rows of every table in a form both databases share, the state of a switch, marks and holds | `eggmail-storage`, module `transfer` |
| The bundle: files, manifest, secrets | `eggmail-storage-portability`, module `bundle` |
| The steps: preflight, export, import, verify, activate, roll back, finalize | the same package, module `engine` |
| Stopping and starting mail, the settings file, the text for deployments that set variables | `eggmail-server`, module `switching` |
| `mta migrate-storage` | `eggmail-server`, module `commands` |

The engine keeps nothing in memory between steps: everything that must survive is in the two databases, so another process can go on.

## States

Source: `Active`, then `Draining` or `Quiescing`, then `Fenced`, then `Finalized` (or `Active` again after a rollback). Target: `Importing`, `Verified`, `Confirmed`, `Active`.

A **fenced** source and a target that is not active yet accept no mail, hand out no work and clean nothing up. The storage itself enforces this on both backends, so it holds whatever the server does and across restarts.

Every queued row also carries a mark: exported rows on the source and imported rows on the target cannot be claimed until the switch is activated or rolled back. This protects against a replica that has not noticed the switch yet.

The fence is set only from the state it expects, so a rollback is never overwritten by another replica's check of the queue.

## The bundle

```
manifest.json                                  format 2.0.0, both sides, settings, SHA-256 per file, rows and checksum per table, secrets
config/<table>.NNNNN.ndjson
stats/, queue/, mail/                          the same; message bodies of a chunk lie beside it in .bodies
history/<table>/<yyyy-MM-dd>.NNNNN.ndjson      one set per day
```

A chunk ends after 5,000 rows or 32 MiB. Every table moves except those that only mean something to the running server: leases, replicas, failed logins, unfinished sign-ins, the switch's own records, and the key ring, which belongs to an installation.

**Mail in object storage is not copied.** Its rows say where it lies; both sides use the same bucket and prefix, and a target described with another place is refused.

**Secrets** are opened with the source's key ring and sealed under a key made from your passphrase (PBKDF2-SHA-256, 600,000 rounds, AES-256-GCM). The import seals them with the target's key ring. A wrong passphrase is noticed before anything is written, and a target without key protection is refused unless you accept it.

Format 1 (the .NET program) cannot be read.

## Checks

Every file's SHA-256 is checked before its first row is used. Afterwards each table's row count and a checksum that does not depend on the order of rows must match. Secrets change when they are sealed again, so they are compared by a keyed digest whose key is itself in the sealed part.

## Interruptions

- Import: a chunk and the note that it is done are stored together. Running it again goes on after the last chunk; a chunk that differs from the one already applied is refused.
- Export of the history goes day by day, and the manifest always lists exactly the finished days.
- The history can also follow after the activation (`--history-after-activation`, then `import --history-only`). `finalize` waits for it.

## Drain or quiesce

`--drain` stops accepting mail and waits until the queue is empty. `--quiesce` stops, waits up to `Switch:QuiesceTimeoutSeconds` for running deliveries, cancels the rest and moves the queue as it is; a delivery is marked as a possible duplicate only when the end of its message had already been sent.

While a switch runs, SMTP answers `421`, the API `503` with `Retry-After`, IMAP refuses changes, and the dashboard shows what is going on. Counters that live in memory are stored before the export, so sending limits and TLS reports go on where they were.

## Activation

- When the settings come from the bootstrap file on the data volume, the new storage is written there, the old file is kept for a rollback, and the server restarts.
- When any of them comes from an environment variable, the command line or a mounted file, nothing is written: the answer is the exact change to make, for Compose and Kubernetes, with secrets named and never shown. The names are those of `deploy/kubernetes`: ConfigMap `eggmail-config`, Secret `eggmail-postgres`. Its manifests set the storage under `env:`, which wins over a ConfigMap: with them, move by applying the overlay of the other storage (`kubernetes/postgres` instead of `kubernetes/sqlite`) and deleting the old StatefulSet or Deployment, not its volume.

Settings of the source that differ from the defaults are carried along so nothing changes silently. Settings saved in the dashboard are rows and move with the data.

A rollback is possible until the activation. It first checks the target, then restores the settings, then discards what was imported.

## The command

`mta migrate-storage preflight | export | import | verify | confirm | activate | rollback | finalize | status`. The source is the configured storage; the target is `--to` with `SwitchTarget:` settings. The passphrase comes from a file or an environment variable, never from an argument. A SQLite directory belongs to one process, so for SQLite the command runs with the server stopped. Exit codes are in [operations.md](../operations.md).

## Tests

Both directions, with and without history, with mailboxes and bodies in the object storage; queued mail that is delivered exactly once afterwards; a delivery that is under way when the switch starts; interruption after each step; changed files, rows and secrets; every refusal; the whole flow through the API and through the command.

## Known gaps

- Import speed has not been measured for the Rust server. It writes row by row in batches, without PostgreSQL's `COPY`, so a large history can take hours: use `--history-after-activation`.
- The generated deployment changes are tested as text, not applied to a cluster.
- A switch started from the command against a running SQLite server is refused; use the dashboard.
