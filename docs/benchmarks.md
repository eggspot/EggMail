# Performance measurement plan

EggMail's primary goal is to be the fastest SMTP server. **Performance is a permanent first-class goal on both storage backends:** the SQLite backend is engineered for large, high-throughput workloads and is not treated as a toy. Because the backends are feature-identical (they differ only in how data is stored), both are benchmarked and optimized **separately on the identical feature set**: same protocol features, same history level, same settings, each backend with its own results, regression gate and budgets. "Lite" and "Full" below are the two backends' default deployment shapes (SQLite and PostgreSQL); they have identical behavioural defaults, including `History:Mode=Full`. This document defines what that claim means and how it is measured. **The Rust server has not been measured yet**, so this document holds no numbers of its own. All targets are proposals to be tuned after the first runs. Claim "fastest" only once an independent run reproduces it.

## Scope of the claim

"Fastest" means **SMTP ingest (accept) throughput and latency**, reported separately from outbound delivery. Do not mix vendor outbound figures with our ingest numbers. (For reference, KumoMTA's published rate is for outbound delivery to a sink: about 3.3M × 100 KB messages/hour on 8 cores.)

## Metrics

- Accepted messages/s and MB/s, measured when the `250` after end-of-data returns
- p50 and p99 transaction latency
- Connections/s, with and without TLS
- RSS, and memory per idle connection
- CPU per 1,000 messages
- Allocations per message

The SQLite backend additionally reports `sqlite_commit_latency_ms`, `sqlite_writer_batch_size`, `sqlite_writer_queue_depth` and WAL size, which also feed the dashboard's advisory storage-pressure indicator (advisory only; backend switching is manual). They are exported as `mta_storage_sqlite_commit_duration_seconds` (a histogram in seconds), `mta_storage_sqlite_writer_batch_size`, `mta_storage_sqlite_writer_queue_depth` and `mta_storage_sqlite_wal_size_bytes`, per database file ([operations.md](operations.md#monitoring)). The PostgreSQL backend additionally reports round trips per message, claim latency, WAL volume and connection-pool saturation; command latency and pool saturation are exported from the driver (`db_client_operation_duration_seconds`, `db_client_connection_count` against `db_client_connection_max`) and claim latency as `mta_delivery_claim_duration_seconds`. Round trips per message and WAL volume are not metrics; they are measured by the benchmark harness.

Because `History:Mode` changes how much is written per message, results always state it. The matrix is backend × history level; the four combinations are all valid. The default for both backends is `Full` history, so the headline numbers use `Full` on the default SQLite backend as well as on PostgreSQL; `StatsOnly` results are published alongside, since any combination is allowed. Default `Full` history means the SQLite backend writes more per message by default than a statistics-only configuration would, which the published results make visible. Switch-engine throughput (export/import of a bundle) is measured separately and is not part of the ingest claim.

## Targets (proposed)

| Budget | Target |
|---|---|
| Heap use per ingested message, without the stored copy of the message | under 2 KB on SQLite |
| Heap use per delivered recipient | under 10 KB with a connection pool that fits the concurrency |
| Memory per idle connection | under 8 KB without TLS, under 40 KB with TLS |
| p99 command latency, local | under 1 ms |
| Ingest, non-durable | at least 5k msg/s per core |
| Outbound to a sink | at least 3k msg/s per core |

The protocol-path rows apply to both backends and are measured separately on each. The 2 KB budget covers the whole ingest path up to the storage write of the SQLite backend: the SMTP session, the handler, the submission service and the rows of the queue and the history. No credible published SQLite commit rate was found, so no throughput target is set for the SQLite backend until the first runs.

## Fairness rules

1. **Report durable and non-durable results as a pair, per backend.** "Durable" means the data is fsynced (or equivalent) before the `250`. Never compare one durable result against another system's non-durable one.
   - **The SQLite backend's default is a non-durable configuration:** `Sqlite:SyncMode=Off` (`synchronous=OFF`) is process-crash-safe but not power-loss-safe, and per the SQLite docs can corrupt the database on an OS crash or power loss. A headline SQLite number measured under the default must therefore always be published next to the durable result with `Sqlite:SyncMode=Full` (and, as a middle point, `Normal`). Config files, WAL/checkpoint settings, history level and message sizes are identical across the pair.
   - **PostgreSQL:** the durable result uses Postgres defaults (WAL synced at commit). A non-durable counterpart for comparison with other servers can use Postgres `synchronous_commit=off` (a Postgres setting that can lose recent commits but not corrupt the database); it is published only as a pair with the durable result. Both are proposals to confirm in the first runs.
   - Comparing SQLite-`Off` against any baseline's durable result is unfair and not allowed; compare like with like (durable vs durable, non-durable vs non-durable).
2. Known baseline behavior: Postfix fsyncs queue files; KumoMTA's spool flush defaults to `false`; Haraka's behavior is **unverified**.
3. Baselines run on **identical hardware under our own harness**. Do not cite vendor numbers as baselines (Haraka, for example, claims only "thousands of messages per second" without a benchmark).
4. Use a sink that creates back-pressure. KumoMTA's testing docs warn that discard-everything sinks distort results.
5. Never test against the public internet.
6. Publish results per release with hardware, message size and concurrency, using the **median of at least 3 runs**.
7. Include a reproducible compose setup in the repository, using the released single image ([release.md](release.md)) so the numbers describe what users run. A quick-start user gets the SQLite backend with `Sqlite:SyncMode=Off` and `Full` history: that exact default configuration is benchmarked, and published with its durable (`Sqlite:SyncMode=Full`) pair.
8. **The two backends are reported separately**, never blended into one number, and always on the identical feature set and history level. A cross-backend comparison is informational only, is made at the same `History:Mode`, and carries the same durable/non-durable pairing.
9. Disk and filesystem for SQLite runs are published (device type, local vs cloud block, filesystem), because that backend is bound by the local disk. PostgreSQL runs publish the server version, instance/storage class and HA setup.

## Baselines

- Required: Postfix, KumoMTA, Haraka
- Optional: Stalwart, mox
- Cut order: baselines beyond Postfix and KumoMTA are cuttable ([plan.md](plan.md#cut-order))

## Tools

| Program | What it does |
|---|---|
| `mta-tools load` | Our load generator: closed loop or paced, STARTTLS and AUTH, pipelining, a mix of sizes, reconnecting through outages. No maintained standalone tool covers TLS and pipelining |
| `mta-tools sink` | A receiver that accepts and discards mail, with an optional delay per message (back-pressure) |
| `mta-bench steps` | Time per call of single steps: MIME, DKIM, DNS, SPF/DMARC/ARC, tokens, submission, delivery, storage and mailboxes on both backends |
| `mta-bench pipeline` | The real server in one process with the load generator as client and the sink as destination |
| `mta-bench smtp` | The SMTP server alone, in plain text and without storage |
| `mta-bench-allocations` | The same three commands with an allocator that counts: heap use per call and per message. Its times are not comparable with those of `mta-bench` |

All of them are in `src/eggmail-bench` and explain their options with `--help`. For cross-checks: Postfix `smtp-source` and `smtp-sink` (no pipelining, no TLS, documented as unsupported), KumoMTA's `traffic-gen` and Smart Sink, and `swaks` for correctness only.

Profiling uses the tools of the platform on a release build with symbols (`CARGO_PROFILE_RELEASE_STRIP=none CARGO_PROFILE_RELEASE_DEBUG=line-tables-only`): `perf` or `samply` for time, `heaptrack` or Instruments for memory.

## Workload parameters to publish and vary

Message size, concurrency, TLS on/off, pipelining on/off, recipients per message, durable vs non-durable commit, backend (SQLite and PostgreSQL separately), `History:Mode` (`StatsOnly`, `Full`) and `Sqlite:SyncMode` (`Off`, `Normal`, `Full`).

## Unverified

- The commit rate of SQLite on an SSD with any `synchronous` setting, including the default `OFF`
- Haraka's ingest behaviour and fsync policy
- The throughput of the storage switch and of a history change on both backends
- All targets above

## Running the programs

```sh
cargo build --release -p eggmail-bench
target/release/mta-tools sink --port 2525
target/release/mta-tools load --port 2525 --connections 16 --messages 100000 --size 2048 --pipelining
target/release/mta-bench steps --groups protocol --only dkim
target/release/mta-bench pipeline --phase ingest --sync off --messages 50000
```

`load` reports accepted messages/s, MB/s and the p50, p95 and p99 latency of a transaction, and with `--server-pid` the server's CPU time per 1,000 messages. The options for hours-long runs are described in [soak.md](soak.md).

`steps --groups mailboxes` delivers to eight mailboxes at the same time and then fills one mailbox with 100,000 messages. In that mailbox it times the first page of conversations, a page from the middle as a mail app reads it, searches for a common and a rare word, a sync, and marking a message as read. Filling it takes most of the run, and `--only` does not skip that.

PostgreSQL is measured when `EGGMAIL_BENCH_POSTGRES` holds the connection string of an **empty** database; every run needs a new one.

`mta-bench pipeline` has three phases. `ingest` accepts mail and never delivers it. `delivery` accepts everything first and then measures the delivery alone. `both` does both at the same time, which is how a server really works.

## Automation (GitHub Actions)

Three workflows, all separate from `ci` and `release`. None of them runs on a pull request.

| Workflow | Trigger | What it does |
|---|---|---|
| `bench-gate` | weekly (Monday 04:41 UTC, skipped when `main` has no commit in the last 8 days) and manual | Measures **heap use per message** in two ways and compares it with `bench/baseline/allocations.json`; fails above the thresholds |
| `bench-throughput` | manual | Runs `bench/run-local-matrix.sh` and the start-up measurement; publishes the raw JSON and a table with every durable and non-durable pair side by side |
| `soak` | manual (a monthly schedule exists and is off until the repository variable `SOAK_SCHEDULE_ENABLED` is `true`) | Hours of load against the real server with `kill -9`, backup and restore drills and a PASS/FAIL verdict: [soak.md](soak.md) |

### The allocation gate

How much memory a step asks for does not depend on how fast or how busy the machine is, so a shared runner can gate on it. Two measurements, both from `mta-bench-allocations`:

- **Per step (exact).** `steps --json`: bytes per call of each step, measured alone. Every step the baseline names must be there. **Threshold: +5 %.** A step with a baseline of zero fails above 16 bytes.
- **Per accepted message through the real server.** 20,000 messages of 2 KB over 8 connections, SQLite, `Sqlite:SyncMode=Off`, `History:Mode=Full`, no delivery: the heap use of the whole process divided by the accepted messages. It includes background work such as batched writes, so it varies a little between runs of the same code. **Threshold: +10 %.**

A value above the baseline plus the threshold fails the workflow, and the summary names the measurement. A value that far below the baseline is reported as an improvement and does not fail. To accept a change, copy `bench-candidate.json` from the artifacts of the run over `bench/baseline/allocations.json` in the same pull request and fill in `recordedOn`. For a branch that touches the ingest path: `gh workflow run bench-gate --ref <branch>`.

The baseline was recorded on 2026-12-23 from the first run of the Rust server. The gate does not cover delivery, PostgreSQL, throughput or latency.

### The throughput run

`gh workflow run bench-throughput --ref <branch>` (inputs: messages per run, runs of each configuration, PostgreSQL on or off, and `compare_with`, a commit that is measured as well). Runners have different processors, and the same code was 40 % slower on one than on another: compare two versions only within one run, with `compare_with`. The matrix is defined once, in `bench/run-local-matrix.sh`, so a laptop and the runner measure the same thing:

| Backend | Non-durable | Durable | History | What |
|---|---|---|---|---|
| SQLite | `Sqlite:SyncMode=Off` (the default) | `Full`, and `Normal` (survives a killed process and a crash of the operating system, may lose the last commits on power loss) | `Full` | ingest (accepted messages/s) |
| SQLite | `Off` | `Full` | `StatsOnly` | ingest |
| SQLite | `Off` | `Full` | `Full` | end-to-end recipients/s to the sink (a third of the messages: delivery is the slow part) |
| PostgreSQL 17 | `synchronous_commit=off` (set per connection) | the default (`synchronous_commit=on`, `fsync=on`) | `Full`, `StatsOnly` | ingest |
| PostgreSQL 17 | `synchronous_commit=off` | the default | `Full` | end-to-end recipients/s |

The runs are interleaved (run 1 of every configuration, then run 2, and so on), so a slow minute on a shared machine does not fall on one side of a pair. The table "Durable and non-durable, side by side" gives the median and range of each side, the ratio and the p99 of each; a number without its pair is not a result (fairness rule 2). The label **"GitHub-hosted ubuntu-latest, noisy, not publishable"** stands above it: the load generator, the server, the sink and the database share one machine that other jobs also share, so these numbers show trends and catch mistakes of an order of magnitude, nothing more.

### The same matrix on a laptop or a server of your own

```sh
bench/run-local-matrix.sh                       # everything, 3 runs of 30,000 messages each
bench/run-local-matrix.sh --quick               # one run of 10,000, to check the setup
bench/run-local-matrix.sh --messages 50000 --runs 5 --out ~/eggmail-bench --postgres local
```

It needs the Rust toolchain and python3. The PostgreSQL rows need either `initdb`, `pg_ctl` and `psql` on `PATH` (the script creates a throwaway cluster inside the results folder and stops it at the end) or docker; with neither they are skipped and `matrix.md` says so. The results folder holds one `<backend>-<sync>-<history>-<phase>.run<N>.json` per run, `machine.txt` (CPU, memory, disk, compiler), `run.log` and `matrix.md`, the table to paste into a report.

What a durable commit costs depends on the drive and on how the operating system flushes it: a laptop drive with a volatile cache and a server drive with power-loss protection give very different pairs. Record the machine and the operating system next to any number you quote.

## Baseline comparison: Postfix and KumoMTA (`bench/compare`)

`bench/compare/compose.yaml` is the reproducible setup fairness rule 7 asks for: EggMail (the released image), Postfix from Debian's package and KumoMTA, driven by the same load generator into the same sink on one private network.

**Status: written, never run.** The Postfix configuration and the KumoMTA policy were written from the documentation of the two projects and will probably need small fixes on the first run; check the option names against the KumoMTA version in use. It needs Docker and a quiet Linux host for its numbers to mean anything.

One system at a time, so that they do not compete for the host:

```sh
cd bench/compare
docker compose --profile eggmail up -d --build --wait
docker compose run --rm load load --host eggmail --port 5587 --starttls --connections 32 --messages 200000 --size 2048 \
    --auth "$(cat results/auth.txt)" --label eggmail-sqlite-off --json /out/eggmail-sqlite-off.json
docker compose --profile eggmail down -v

docker compose --profile postfix up -d --build --wait
docker compose run --rm load load --host postfix --port 25 --connections 32 --messages 200000 --size 2048 \
    --label postfix --json /out/postfix.json
docker compose --profile postfix down -v

docker compose --profile kumomta up -d --wait
docker compose run --rm load load --host kumomta --port 25 --connections 32 --messages 200000 --size 2048 \
    --label kumomta --json /out/kumomta.json
docker compose --profile kumomta down -v
```

The results are in `bench/compare/results`, which `down -v` does not touch.

| System | Non-durable | Durable |
|---|---|---|
| EggMail | `EGGMAIL_SYNC=Off` (default) | `EGGMAIL_SYNC=Full` |
| Postfix | `-f compose.yaml -f compose.postfix-tmpfs.yaml`: the queue is in memory | default: queue files are fsynced |
| KumoMTA | `KUMO_SPOOL_FLUSH=false` (its default) | `KUMO_SPOOL_FLUSH=true` |

- `SINK_DELAY_MS` gives the sink a delay per message (fairness rule 4).
- EggMail asks for STARTTLS and a password on its submission port; the two baselines take mail from the private network without either. That favours them slightly: say so next to any number.
- Pin the images (`EGGMAIL_IMAGE`, `KUMOMTA_IMAGE`) by digest, and publish the digests with the CPU, kernel, filesystem and device of the host.
- Haraka, Stalwart and mox are not included.

## Measurements so far

**GitHub-hosted `ubuntu-latest`, noisy, not publishable.** One run of `bench-throughput` on 2026-12-23: 4 shared cores (Xeon Platinum 8573C), 16 GB, 16 connections, messages of 2048 bytes. The load generator, the server, the sink and the database share the machine. Medians of three runs.

| Backend | History | What | Non-durable | Durable | Ingest p99 ms (non-durable / durable) |
|---|---|---|---:|---:|---|
| SQLite | `Full` | ingest msg/s | 14,714 | 2,404 (`Full`), 3,958 (`Normal`) | 2.0 / 18.8, 23.0 |
| SQLite | `StatsOnly` | ingest msg/s | 20,524 | 4,510 | 1.6 / 15.1 |
| SQLite | `Full` | end-to-end recipients/s | 3,071 | 1,962 | 9.6 / 14.8 |
| PostgreSQL | `Full` | ingest msg/s | 6,105 | 5,408 | 4.9 / 5.2 |
| PostgreSQL | `StatsOnly` | ingest msg/s | 9,316 | 8,284 | 2.8 / 3.1 |
| PostgreSQL | `Full` | end-to-end recipients/s | 1,384 | 1,365 | 27.4 / 26.4 |

The program is 38.9 MiB on Linux x64. It is ready 0.17 s after its first start and 0.02 s after a restart (medians of seven).

Heap use per accepted message, SQLite, `Full` history: 37.3 KB for the whole process (the allocation gate above). The 2 KB budget is not comparable yet: it leaves out the stored copy of the message, which this figure contains.

Filling a mailbox with 100,000 messages, 500 at a time, on SQLite: 0.15 ms a message ([run 51476380542](https://github.com/eggspot/EggMail/actions/runs/51476380542)). The first run needed 8.2 ms: some lookups read the whole mailbox.

Sharing the delivery workers between tenants (decision 153) costs nothing that could be measured: ingest and delivery on both databases stayed within the spread of the version before it, on the same machine ([run 51490651420](https://github.com/eggspot/EggMail/actions/runs/51490651420)). With one tenant, as in that run, only its index is new.

The end-to-end rates are far below the target of 3,000 recipients/s per core. They were taken with everything on four shared cores, so they do not say where the time goes; that needs a profile on a quiet machine.

The measurements of the earlier .NET server, among them three rounds of work on its memory use, are in the history of this file in git; they say nothing about the server in this repository today. What was learned about the design and still holds is in decisions 64 to 68, 83, 89 and 108 to 110 of [decisions.md](decisions.md).
