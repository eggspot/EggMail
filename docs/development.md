# Development guide

## What you need

- Rust. `rust-toolchain.toml` names the version, and `rustup` installs it on the first build.
- A C compiler, for SQLite and the cryptography library: `build-essential` on Debian and Ubuntu, the Xcode command line tools on macOS, and on Windows the Visual Studio Build Tools with "Desktop development with C++" **and a Windows SDK**. In Git Bash on Windows, `link` is a different program than the linker; without the SDK the build fails with a message about `link: extra operand`.
- Node 24 and npm for the web apps.
- Optional: PostgreSQL 15 or later for the storage tests. Docker is **not** used for development (project rule); the image is built by GitHub Actions only.

## Build and test

```sh
cargo test --workspace              # everything
cargo test -p eggmail-mime          # one package
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
```

**Tests that need a service** are skipped when its variable is not set. With `EGGMAIL_REQUIRE_EXTERNAL_TESTS=1`, as in CI, a missing one is a failure.

| Variable | Service |
|---|---|
| `EGGMAIL_TEST_POSTGRES` | A PostgreSQL server, as `Host=localhost;Username=postgres;Password=...;Database=postgres`. The user must be allowed to create databases and roles; every test makes its own database |
| `EGGMAIL_TEST_ACME_DIRECTORY` and the others below | The test certificate authority Pebble |

**A real bucket is never required.** Every object storage test runs against a bucket of our own. To check a real one (Cloudflare R2, Amazon S3 or another service that speaks S3), name it and run `cargo test -p eggmail-objects real_bucket`. The test writes about 6 MB below `eggmail-test/` and deletes it again. Give the key access to that bucket only.

| Variable | Value |
|---|---|
| `EGGMAIL_TEST_BUCKET_ENDPOINT` | Address of the service, such as `https://<account>.r2.cloudflarestorage.com` |
| `EGGMAIL_TEST_BUCKET_NAME` | Name of the bucket |
| `EGGMAIL_TEST_BUCKET_ACCESS_KEY_ID`, `EGGMAIL_TEST_BUCKET_SECRET_ACCESS_KEY` | The key |
| `EGGMAIL_TEST_BUCKET_REGION` | Region, `auto` by default (right for R2) |

Run the storage tests on PostgreSQL before you open a pull request that touches SQL: both databases must behave the same.

## The code

| Package | What it does |
|---|---|
| `eggmail-core` | Addresses, network rules, secrets, clocks, counters, limits: what several packages share |
| `eggmail-mime`, `eggmail-dkim`, `eggmail-auth`, `eggmail-dsn`, `eggmail-dns`, `eggmail-tls` | Messages; signatures; SPF, DMARC and ARC; bounces; DNS; MTA-STS, DANE and TLS reports |
| `eggmail-smtp-protocol`, `eggmail-smtp-server`, `eggmail-smtp-client`, `eggmail-imap-server`, `eggmail-import` | The mail protocols, and reading old mail from accounts and files |
| `eggmail-calendar`, `eggmail-dav`, `eggmail-webauthn` | Calendar entries and contact cards; CalDAV and CardDAV; passkeys |
| `eggmail-storage`, `eggmail-storage-portability`, `eggmail-objects` | Both databases; moving between them; object storage |
| `eggmail-policy`, `eggmail-delivery`, `eggmail-webhooks`, `eggmail-http-client`, `eggmail-observability` | Limits and retries; sending mail; webhooks; outgoing HTTPS; metrics and logs |
| `eggmail-mcp`, `eggmail-gateway` | Tools for AI programs; servers without a public address |
| `eggmail-server` | Everything put together: settings, SMTP and IMAP for mailboxes, API, OAuth, commands. Builds the program `mta` |
| `eggmail-testkit`, `eggmail-fuzz-targets`, `eggmail-bench` | Never shipped: test doubles, fuzz targets, measurements |

The protocol packages take only the dependencies that decision 135 names; `src/eggmail-server/tests/suite/architecture.rs` checks that, that no package is left out of the workspace rules, and that nothing for tests is shipped. `docs/components/` describes the parts in detail.

Tests of a package are in `tests/suite/`, one binary with one module per subject, and are named as sentences: `a_full_mailbox_refuses_the_recipient`. Tests of private functions are in a `tests` module beside the code.

## Run it locally

```sh
cargo run -p eggmail-server --bin mta -- serve --Sqlite:DataDirectory=./data --Hostname=localhost
```

SMTP is on 5587 (STARTTLS), 4465 (implicit TLS), 2525 and 2526 (received mail), IMAP on 4993, and the API on 8080 (HTTP) and 8443 (HTTPS, self-signed). The first start prints the administrator's password. Settings come from, strongest first: the command line, environment variables (`Storage__Backend=Postgres`), `bootstrap.json` in the data directory, `appsettings.json` beside the program, settings saved in the dashboard, defaults.

**The web apps** are served from `wwwroot` beside the program. To see your build of them in the running server:

```sh
(cd dashboard && npm ci --ignore-scripts && npm run build) && (cd webmail && npm ci --ignore-scripts && npm run build)
mkdir -p target/debug/wwwroot/mail
cp -R dashboard/dist/. target/debug/wwwroot/ && cp -R webmail/dist/. target/debug/wwwroot/mail/
```

To work on one of them, `npm run dev:mock` in `dashboard/` or `webmail/` needs no server: it starts Vite with an imitation of the API and example data. See [components/dashboard.md](components/dashboard.md) and [components/webmail.md](components/webmail.md).

## Browser tests

`npm run e2e` in `dashboard/` or `webmail/` (after `npx playwright install chromium`) drives Chromium against the real server, with DNS, the recipients' mail server and webhook receivers played by the tests. Both web apps must be built. The tests build the server themselves (a release build, so the first run takes a while), or use the one `EGGMAIL_E2E_BINARY` names. They need `openssl`, and for the storage switch `psql` with `EGGMAIL_TEST_POSTGRES` or the PostgreSQL programs.

## Certificate tests with Pebble

The order and renewal of certificates run in two ways. A scriptable certificate authority and a Cloudflare of our own run in every `cargo test` and play every failure we know. [Pebble](https://github.com/letsencrypt/pebble), the test server of Let's Encrypt, checks that we speak the protocol correctly; its tests (`pebble.rs` in `eggmail-server`) are skipped unless `EGGMAIL_TEST_ACME_DIRECTORY` is set. What neither proves is in [testing-offline-coverage.md](testing-offline-coverage.md).

CI starts Pebble with `.github/scripts/start-pebble.sh`. Without Docker, take the programs from Pebble's releases page (version 2.10.1, as in CI) and the certificates from its source:

```sh
# 1. DNS for the test names on :8053, managed on :8055. Its own challenge servers are off: DNS-01 is answered through the management
#    address and HTTP-01 by the tests on :5002. IPv4 only, so Pebble connects to 127.0.0.1.
pebble-challtestsrv -http01 "" -https01 "" -tlsalpn01 "" -doh "" -defaultIPv6 ""
# 2. Pebble, from its own source folder (it reads test/certs).
PEBBLE_VA_NOSLEEP=1 PEBBLE_WFE_NONCEREJECT=0 PEBBLE_AUTHZREUSE=100 pebble -config <repo>/.github/pebble/pebble-config.json -dnsserver 127.0.0.1:8053
# 3. Optional: a second Pebble that wants external account binding, on ports 14100 and 15100.
PEBBLE_VA_NOSLEEP=1 PEBBLE_WFE_NONCEREJECT=0 PEBBLE_AUTHZREUSE=100 pebble -config <repo>/.github/pebble/pebble-config-eab.json -dnsserver 127.0.0.1:8053
# 4. The tests.
EGGMAIL_TEST_ACME_DIRECTORY=https://localhost:14000/dir \
EGGMAIL_TEST_ACME_EAB_DIRECTORY=https://localhost:14100/dir \
EGGMAIL_TEST_ACME_CA_FILE=<pebble>/test/certs/pebble.minica.pem \
  cargo test -p eggmail-server pebble
```

| Variable | Meaning |
|---|---|
| `EGGMAIL_TEST_ACME_DIRECTORY` | Pebble's directory. Its management address is the same host, port + 1000 |
| `EGGMAIL_TEST_ACME_EAB_DIRECTORY` | The second Pebble (its keys `kid-1` and `kid-2` are those in `pebble-config-eab.json`) |
| `EGGMAIL_TEST_ACME_CA_FILE` | The certificate that signed Pebble's own HTTPS certificate |
| `EGGMAIL_TEST_ACME_CHALLTESTSRV` | Management address of the DNS server, `http://localhost:8055` by default |
| `EGGMAIL_TEST_ACME_HTTP_PORT` | The port where Pebble looks for HTTP-01 answers (`httpPort` in its configuration), 5002 by default. The tests listen there |

Pebble knobs: `PEBBLE_VA_NOSLEEP=1` removes the random 1 to 5 s validation delay; `PEBBLE_WFE_NONCEREJECT=0` and `PEBBLE_AUTHZREUSE=100` make the CA deterministic (by default it rejects 5 % of nonces and reuses a valid authorization in half of the orders). **`PEBBLE_AUTHZREUSE=0` does not turn reuse off**: Pebble draws `rand.Intn(100) > percent`, so 0 still reuses in 1 % of the orders, which made the tests flake with "Cannot update challenge with status valid"; 100 reuses always, and two tests assert exactly that (the second order of a name publishes no TXT record). Do not use `PEBBLE_VA_ALWAYS_VALID`: the tests rely on real validation. With its own configuration Pebble picks one of its certificate profiles (90 or 6 days) at random for each order; both of our configurations offer the 90 days only, and the tests derive the renewal schedule from the issued certificate. **Pebble cannot honour `replaces` for about one certificate in 250**: it files the order of an issued certificate under the hex of the serial without leading zero bytes, but looks the certificate id of a `replaces` up under the hex of the DER INTEGER content, which has a leading 00 byte when the serial's high bit is set (RFC 9773 says to include it, and we do). For such a certificate it answers 500 "could not find order resulting in the given certificate serial number" every time; the server falls back to a plain order (as it should), but a test that needs the CA to *accept* the link must not use that certificate. On macOS repeated runs can exhaust the ephemeral ports Pebble uses for its DNS queries ("can't assign requested address"); wait a minute between runs.

## Fuzzing

`cargo test -p eggmail-fuzz-targets` runs every target on its seeds, on past findings and on a fixed number of mutations. The long runs, guided by coverage, are the `fuzz` workflow; on Linux you can run one yourself:

```sh
cargo install --locked cargo-fuzz@0.13.2
cargo fuzz build --sanitizer none
EGGMAIL_FUZZ_TARGET=mime fuzz/target/x86_64-unknown-linux-gnu/release/any_target -max_total_time=600 fuzz/corpus/mime
EGGMAIL_FUZZ_TARGET=mime fuzz/target/x86_64-unknown-linux-gnu/release/any_target path/to/crash-file      # one input again
```

The targets, and what to do with a finding: [security.md](security.md#fuzzing).

## Load, benchmarks and endurance

`eggmail-bench` has the load generator, the sink, and the measurements ([benchmarks.md](benchmarks.md)). `bench/run-local-matrix.sh` measures both databases with safe and unsafe disk settings. `bench/soak/run-soak.sh --hours 2 --backend sqlite` puts hours of load on a real server, kills it, restores a backup and judges the result ([soak.md](soak.md)).

## Tests and time

Tests never assert elapsed time, throughput or memory of the process: those measure the load of the machine, not the code. Waits are signals, or polls with a limit far above any plausible load. "Does not hang" is a generous limit that only turns a hang into a failure. Time in the server comes from a `Clock`, which tests move by hand.

The accelerated tests put days to a year of virtual time on both databases in seconds ([testing-offline-coverage.md](testing-offline-coverage.md#accelerated-lifecycle-and-leaks)). `EGGMAIL_ACCEL_SCALE=10` makes them ten times longer, and `EGGMAIL_ACCEL_SEED` repeats a random one. They do not replace real hours of load.

## Conventions

- One branch per piece of work, a pull request into `main`, a squash merge after the diff was reviewed twice.
- Warnings are errors. `unsafe` is forbidden. Functions that can fail return an error type of their own; `unwrap` is not used outside tests, and `expect` says why it cannot fail.
- No comments in code: names, small functions and tests say it. The reasons are in [decisions.md](decisions.md).
- Every behaviour a decision names has a test. When the code shows that a decision was wrong, change [decisions.md](decisions.md), [design.md](design.md) and [progress.md](progress.md) in the same pull request.
- A new dependency needs a reason in the pull request, an exact version at least seven days old, and a licence that `deny.toml` allows.
- Settings, metrics and API routes are compared with the documentation by tests, so change both together.

## Continuous integration

`.github/workflows/ci.yml` starts on every pull request. The job `changes` runs `.github/scripts/changed-code.sh`; for documentation alone the other jobs are skipped, and for the web apps alone those of the server (`docs/operations.md`, `docs/api.md`, `web-shared/problem.ts` and `dashboard/src/api/types.ts` count as code of the server, because its tests read them). Otherwise these run side by side:

| Job | What it runs |
|---|---|
| `checks` | formatting, `cargo deny` (advisories, licences, sources), shellcheck, the scripts' own tests, Compose files and Kubernetes manifests (`kustomize`, `kubeconform`) |
| `lint` | clippy on Linux, Windows and macOS |
| `test` | all tests on Linux, Windows and macOS: the server package and the other packages side by side. The tests that need PostgreSQL 17 or Pebble run on Linux only |
| `web` | for each web app: npm signatures, types and lint, tests, build, content security policy, size limits |
| `browser` | both web apps in Chromium against the real server |
| `build-test` | ends green only when all of them passed or had nothing to do. This is the check to require |

The other workflows are listed in [release.md](release.md#all-workflows-at-a-glance).
