# Operations guide

How to run EggMail. Everything here is about behaviour that exists in the code; items that are not built yet are marked.

## Deploying

Going live for the first time (server, outbound port 25, PTR, DNS, real-mailbox tests, ACME, audit, soak, release)? Follow the step-by-step [go-live checklist](go-live-checklist.md); this guide is the reference it points into.

Tested deployment files are in `deploy/` (the release workflow tests them against the image it builds: the PostgreSQL compose file on every build, the SQLite compose file, the Unbound sidecar and the Kubernetes manifests on tags and manual runs, not on the daily nightly; [release.md](release.md)):

| Deployment | Files | Notes |
|---|---|---|
| Docker Compose, SQLite (default) | `deploy/compose/compose.yaml` | The quick start with `EGGMAIL_*` variables: one container, one volume at `/data`, one replica. Read-only root filesystem, no capabilities, 60 s stop grace |
| Docker Compose, PostgreSQL | `deploy/compose/compose.postgres.yaml` | The quick start plus one variable, `EGGMAIL_DATABASE`: EggMail plus `postgres:17`; one database role for both duties (use a managed PostgreSQL with an owner and a runtime role in production) |
| DANE: local validating resolver | `deploy/compose/compose.unbound.yaml` (add with a second `-f`), `deploy/kubernetes/components/unbound` | Unbound sidecar, sets `Dns:Servers`, `Dns:RequestDnssec` and `Dns:TrustAuthenticatedData` together |
| Kubernetes, SQLite | `deploy/kubernetes/sqlite` | StatefulSet (one replica, ReadWriteOnce claim), `fsGroup` for the volume, startup/liveness (`/healthz`) and readiness (`/readyz`) probes |
| Kubernetes, PostgreSQL | `deploy/kubernetes/postgres` | Deployment (raise `replicas` for availability; read [Running more than one replica](#running-more-than-one-replica) first), connection strings from a Secret |
| Both Kubernetes variants | `deploy/kubernetes/base` | Services (SMTP as a LoadBalancer with `externalTrafficPolicy: Local` so client addresses survive), NetworkPolicy of design 7.1, ConfigMap |

Things that are easy to get wrong:

- **Healthcheck command.** The chiseled image has no shell and `/app` is not on `PATH`: use `["CMD", "/app/mta", "--healthcheck"]` (the `HEALTHCHECK` of the image does). `["CMD", "mta", "--healthcheck"]` fails with "executable file not found in $PATH". The release workflow checks this on every build (`deploy/smoke/image.sh` prints the image's `PATH` and tries `mta`).
- **First administrator.** Docker and Compose: nothing to do, a password is generated and printed once (see [Quick start](#quick-start-and-the-minimal-environment)); `EGGMAIL_ADMIN_PASSWORD` in the compose file chooses it, or a file secret through `EGGMAIL_ADMIN_PASSWORD_FILE` (the file must be readable by uid 1654: Compose does not apply `uid` or `mode` to file secrets outside Swarm). Kubernetes: a Secret mounted at `/run/secrets/eggmail` (`Dashboard__BootstrapAdminPasswordFile`). Or `mta admin create` while the SQLite server is stopped. Further users are made in the dashboard or the API while the server runs (see "Users while the server runs").
- **First sending domain.** Set `Domains__Bootstrap=example.com`: the first start registers the domain, generates its DKIM key and writes the DNS records to create into the log (one JSON line per line of the zone file, category `Mta.domains`: `docker compose logs eggmail | grep Mta.domains`); the dashboard shows them with a **Check DNS** button (see "Adding a sending domain and its DNS records").
- **Volume ownership.** The image prepares `/data` for uid 1654; a new Kubernetes volume is owned by root, hence `fsGroup: 1654` in the StatefulSet.
- **Inbound port 25** (bounces, and received mail with `Inbound:Enabled`) needs a public MX record and a platform that offers inbound 25 (many load balancers do not). It maps to the port-25 listener 2526 of the container, which accepts nothing but the signed bounce addresses (and, with inbound mail on, the recipients of the domains tenants enabled); it is not a submission port, see [Ports](#ports). **Check that the client address survives:** `-p 25:2526` on Docker Desktop (macOS, Windows), with the rootless engine, or through the userland proxy delivers every connection from the gateway or loopback address, which makes SPF and the per-address limits of inbound mail meaningless; use host networking or a setup without source NAT ([Inbound mail](#inbound-mail)).
- **Kubernetes NetworkPolicy** is enforced only by a CNI that implements it; the smoke test applies the policy on kind but does not test enforcement.

## Quick start and the minimal environment

### One command, no configuration

```sh
docker run -d --name eggmail -p 587:5587 -p 465:4465 -p 2525:2525 -p 8443:8443 \
  -v eggmail-data:/data ghcr.io/eggspot/eggmail:nightly
docker logs eggmail          # the generated dashboard password, printed once (see below)
```

That is a working mail server: SMTP submission with AUTH on 587 (STARTTLS), 465 (implicit TLS) and 2525, the API and dashboard on `https://<host>:8443`, SQLite in the volume. The first start creates everything it needs by itself and says what it did in the log:

- the data directory and the SQLite files in `/data` (a data directory that cannot be written stops the start with the reason: in Docker use a named volume, or `chown 1654:1654` a bind-mounted directory);
- the Data Protection key ring and the VERP key, kept in the config database (the key ring is unprotected until you set `Secrets:KeyProtection`; the log says so). The VERP key is protected by that key ring (table `verp_key`, decision 107), so keep the key ring and its certificate with the database: a start that cannot open a VERP key stops with the reason. Replicas that start together on an empty database share one VERP key: the first creates it under a lease and the others read it;
- the **first dashboard administrator** `admin` with a **generated password**, printed once in a block delimited by `==== EGGMAIL FIRST START: DASHBOARD ADMINISTRATOR ====` and `==== END OF THE ONE-TIME PASSWORD (it is never shown again) ====`. It goes to the console only (never into the structured log that an OTLP exporter might ship), only the first time, and only if no administrator exists. It is a **temporary** password: the dashboard accepts nothing but a new password at the first sign-in (the API answers `403 password_change_required` to everything else), and the generated one stops working with that. Until someone signs in, **it is as readable as the container log**: Docker's log files and drivers, a Kubernetes log shipper or a collector all keep the console output, and the password has no expiry and stays valid until it is changed, so sign in right after the first start (or choose the password yourself, below, and nothing is printed). To choose the password yourself set `EGGMAIL_ADMIN_PASSWORD_FILE` (a mounted secret, preferred) or `EGGMAIL_ADMIN_PASSWORD` before the first start: then nothing is printed and the password you set is the one that stays. **If you lose the password** see [Lost password](#lost-password);
- a **self-signed certificate** for `Hostname`, used by STARTTLS, implicit TLS and the dashboard. Every start says so in the log (`Serving a SELF-SIGNED certificate ...`), the API reports the warning `self_signed_certificate`, and the dashboard shows a persistent banner on every page, including the sign-in page. Clients that verify certificates (browsers, most mail clients) will complain until you set up a real one (`EGGMAIL_HOSTNAME` with `EGGMAIL_ACME_EMAIL`, or upload one). Mail servers that receive your mail do not require a trusted certificate from a sender;
- a **DKIM key per sending domain**, generated when the domain is added (dashboard, API, or `EGGMAIL_DOMAINS`); the dashboard then shows the DNS records to publish.

What is left to do in the dashboard: add each **sending domain** (it shows the DNS records to publish; the domain sends once its DKIM record verifies), create an **SMTP credential** or an **API key** (Credentials), and point the application at port 587 or `POST /api/v1/messages`.

A start that cannot work is refused: the exit code is 2 and the message names the variable and says what to set (`configuration error: EGGMAIL_ACME_EMAIL needs EGGMAIL_HOSTNAME: ...`).

### The simple environment variables

A small, fixed set of variables for the common cases. They are **documented aliases** for configuration keys, not a second configuration system: the keys of [Configuration](#configuration) stay authoritative. Precedence, highest first: command line, `EGGMAIL_HOSTNAME`, long-form environment variables (`Acme__Email`, ...), the other `EGGMAIL_*` variables, the bootstrap file and `appsettings.json`, settings stored in the database, built-in defaults. `EGGMAIL_HOSTNAME` is the one alias above the long-form environment: configuration keys are not case sensitive, so the `HOSTNAME` variable that Docker and Kubernetes set in every container (the container id or pod name) is the key `Hostname` and would otherwise beat it. So a key set the long way is never changed by an alias, and the dashboard shows a key set by an alias as set by the deployment. A blank value counts as unset. A list (`Acme:Domains`) belongs to the highest layer that mentions it, as a whole: `EGGMAIL_HOSTNAME` with `EGGMAIL_ACME_EMAIL` gives exactly that one domain, whatever a mounted `appsettings.json` lists. The test `EnvironmentAliasesTests` keeps this table and the code identical; a value that is wrong is reported by the name of its variable and never repeated (a relay address or a connection string can contain a password).

| Variable | Stands for | Meaning |
|---|---|---|
| `EGGMAIL_HOSTNAME` | `Hostname`, `Acme:Domains` | The DNS name of this server, for example `mail.example.com`: the name in SMTP greetings (HELO/EHLO), `Received` headers and generated `Message-ID`s, in the first-run certificate and the name an ACME certificate is ordered for (the dashboard on 8443 serves the same certificate, so browse to this name). It must be the name in the reverse DNS (PTR) of the sending IP address. Refused when it is a URL, has a port, or is an IP address; the log warns about an underscore or a single label, which receiving servers dislike. `docker run --hostname` and the Compose `hostname:` set the container's own name, which is **not** read as a chosen name (the log still says nobody chose one): use `EGGMAIL_HOSTNAME`. When it differs from a `Hostname` in a mounted file or the long-form environment the log says that it overrides it (only `--Hostname=` on the command line is above it). Without it the machine name is used (in Docker a random container id) and the log says to set it; the self-signed certificate then keeps the first name instead of being replaced each time a container is recreated. Setting it replaces a self-signed certificate made for another name |
| `EGGMAIL_ACME_EMAIL` | `Acme:Enabled`, `Acme:Email`, `Acme:Domains` | Contact for the certificate account. **With `EGGMAIL_HOSTNAME` it turns ACME on** for that name (see [TLS certificates and ACME](#tls-certificates-and-acme)); without a host name it is refused |
| `EGGMAIL_ACME_STAGING` | `Acme:Directory` | `true`: order from the Let's Encrypt staging CA (certificates that clients do not trust; use while testing, production rate-limits failures) |
| `EGGMAIL_ACME_DIRECTORY` | `Acme:Directory` | ACME directory URL of any other CA, or a name (`LetsEncrypt`, `LetsEncryptStaging`, `ZeroSsl`). Both CA variables write `Acme:Directory`, the key that wins over `Acme:DirectoryUrl`, so a `DirectoryUrl` in a mounted file cannot override them silently (a long-form `Acme:Directory` in the environment or on the command line still wins, as always). Not together with `EGGMAIL_ACME_STAGING=true` |
| `CLOUDFLARE_API_TOKEN` | `Acme:CloudflareApiToken`, `Acme:Challenge` | Cloudflare token with DNS edit rights; **selects the DNS-01 challenge** (works without inbound port 80, allows wildcard names). Unprefixed on purpose: it is the name Cloudflare's own tooling and the common ACME clients (lego, certbot's plugin, acme.sh) read, so a token you already have works unchanged |
| `CLOUDFLARE_API_TOKEN_FILE` | `Acme:CloudflareApiTokenFile`, `Acme:Challenge` | The same, read from a file (a mounted secret) |
| `EGGMAIL_ADMIN_USER` | `Dashboard:BootstrapAdminUser` | User name of the first administrator (default `admin`). Checked when the administrator is created, so a wrong value does not stop `--healthcheck` or `mta admin create` |
| `EGGMAIL_ADMIN_PASSWORD` | `Dashboard:BootstrapAdminPassword` | Password of the first administrator, 10 to 1,024 characters, white space at both ends trimmed like the contents of the file. Visible to whoever can inspect the container: prefer the file form. Unset (and no file): a password is generated and printed once. Checked only when the administrator is created (while none exists) |
| `EGGMAIL_ADMIN_PASSWORD_FILE` | `Dashboard:BootstrapAdminPasswordFile` | The same password read from a file. A file that cannot be read, or holds a password that is too short, stops the start (while no administrator exists yet). Not together with `EGGMAIL_ADMIN_PASSWORD` |
| `EGGMAIL_DOMAINS` | `Domains:Bootstrap` | Sending domains to register at the start, separated by commas. The registration itself and the DNS records it leads to are described in [DNS records for a sending domain](#dns-records-for-a-sending-domain) |
| `EGGMAIL_DATABASE` | `Storage:Backend`, `Storage:Postgres:RuntimeConnectionString` | **One variable switches from SQLite to PostgreSQL**: a connection string (`Host=db;Database=eggmail;Username=eggmail;Password=...`) or a URL (`postgres://user:password@db:5432/eggmail?sslmode=require`; percent-encode special characters in the password; only `sslmode` is read from the URL). One role serves as schema owner and runtime role, and health warns `postgres_single_role`: for production set `Storage:Postgres:OwnerConnectionString` and `Storage:Postgres:RuntimeConnectionString` separately (the long forms win over this variable). For a database on another host use `sslmode=require` (or `verify-full`; in the `Host=...` form `SSL Mode=Require`): without it the password and the data cross the network in clear text. The schema is created at the start. `/data` still holds the bootstrap file. **If `/data` already holds the SQLite files of an earlier run** (and no bootstrap file from a deliberate switch), the start logs a warning that their content is not used: move it with the Storage switch or `mta migrate-storage` first ([Backend switch](design.md#46-switching-backends-manual-and-symmetric)) |
| `EGGMAIL_RELAY` | `Delivery:Relay:Address` | Optional `host:port` of a smarthost (a name, not an IP address), for networks that block outbound port 25. Kept as the relay route `configuration-relay` for every recipient domain, tried **after** direct delivery fails ([Relay routes and per-domain TLS](#relay-routes-and-per-domain-tls)). TLS mode `implicit` on port 465, `verify` otherwise (`Delivery:Relay:TlsMode` changes it). The route follows the configuration at every start (host, port, TLS mode, login); priority, domains and the enabled flag stay as set in the dashboard; unsetting the variable removes the route |
| `EGGMAIL_RELAY_USER` | `Delivery:Relay:User` | Login on that relay; needs a password |
| `EGGMAIL_RELAY_PASSWORD` | `Delivery:Relay:Password` | Its password (stored encrypted like every relay password) |
| `EGGMAIL_RELAY_PASSWORD_FILE` | `Delivery:Relay:PasswordFile` | The same, read from a file |

Not covered by an alias, because they are rarely needed on a first start: everything else in [Configuration](#configuration) (use `Name__With__Underscores` environment variables, a mounted `appsettings.json`, or the command line).

**Minimal sets**

| Goal | Variables |
|---|---|
| Try it | none |
| A real server with a trusted certificate | `EGGMAIL_HOSTNAME`, `EGGMAIL_ACME_EMAIL` and port 80 published (HTTP-01), or add `CLOUDFLARE_API_TOKEN` instead of port 80 (DNS-01, also for wildcards) |
| ... and your domain ready at the first start | add `EGGMAIL_DOMAINS` |
| Your own administrator password | add `EGGMAIL_ADMIN_PASSWORD_FILE` |
| PostgreSQL | add `EGGMAIL_DATABASE` (one variable) |
| Behind a provider that blocks port 25 | add `EGGMAIL_RELAY` (+ `EGGMAIL_RELAY_USER` and `EGGMAIL_RELAY_PASSWORD_FILE`) |

With Compose the same variables go under `environment:` (the shipped `deploy/compose/compose.yaml` and `compose.postgres.yaml` do exactly that); PostgreSQL needs a database server, so its compose file also has one.

### Ports

| Container port | Publish as | Purpose |
|---|---|---|
| 5587 | 587 | Submission, STARTTLS, AUTH required |
| 4465 | 465 | Submission over implicit TLS |
| 2525 | 2525 | Alternate submission, STARTTLS, for networks that block 587 |
| 4993 | 993 | IMAP over TLS, for mail apps ([Mail apps](#mail-apps-imap-and-smtp)). Nothing uses it while there are no mailboxes |
| 2526 | **25**, for bounces and inbound mail | The **port-25 listener**, the MX receiver. By default it accepts nothing but mail addressed to the signed bounce addresses (`b+token@<Delivery:BounceDomain>`, and `postmaster`/`abuse` there), so that asynchronous bounces and complaints reach EggMail. With `Inbound:Enabled` it also accepts the recipients of the domains tenants enabled for inbound mail and have a route for, and still nothing else (everything else is `550 5.7.1`). It is not a submission or open relay port: it offers no AUTH and queues nothing for delivery. Publish it so that the **client address is kept**: plain `-p 25:2526` does not on Docker Desktop, the rootless engine or the userland proxy (see [Inbound mail](#inbound-mail)). The container runs without privileges and cannot bind port 25 itself, hence `-p 25:2526` maps the public port to it. **Outbound** mail to other servers also uses port 25, but that is a connection the container opens: nothing to publish. Without `Delivery:BounceDomain` and without `Inbound:Enabled` nothing needs inbound 25 |
| 80 | 80, only for ACME HTTP-01 | The built-in challenge listener (`Acme:Http01ListenPort`, default 80). The certificate authority must reach port 80 of `EGGMAIL_HOSTNAME` when `EGGMAIL_ACME_EMAIL` is used without a Cloudflare token, so add `-p 80:80`. It answers `/.well-known/acme-challenge/<token>` and nothing else. Docker lets the non-root image bind port 80; under Kubernetes or rootless Podman set `Acme__Http01ListenPort=8081` and publish `-p 80:8081` ([TLS certificates and ACME](#tls-certificates-and-acme)) |
| 8443 | 8443 | Dashboard and API over HTTPS. Restrict who can reach it: it is an administration surface |
| 8080 | do not publish, or `127.0.0.1:8080:8080` | Plain HTTP: `/healthz`, `/readyz`, `/metrics` for probes and first set-up on the host itself |

### What only you can do outside the container

None of this can be done by the software, and mail does not reach inboxes without it:

1. **DNS for the server**: an `A` (and `AAAA`) record for `EGGMAIL_HOSTNAME` pointing at the server.
2. **Reverse DNS (PTR)** of the sending IP address pointing back at `EGGMAIL_HOSTNAME`. It is set at the provider that owns the address (a control panel setting or a support ticket), not in your zone.
3. **Outbound port 25 must be open.** Many cloud providers block it by default (and unblock it on request); EggMail delivers directly to the recipients' servers on port 25. If you cannot get it opened, set `EGGMAIL_RELAY`.
4. **DNS for every sending domain**: the DKIM `TXT` record the dashboard shows when you add the domain (required), an SPF record that authorizes the sending IP (or the relay) and a DMARC record (advice), plus the `bounce.<domain>` CNAME when `Delivery:BounceDomain` is set. See [DNS records for a sending domain](#dns-records-for-a-sending-domain).
5. **Firewall**: inbound 587/465/2525 for your senders, 8443 for administrators only, 80 for ACME HTTP-01, 25 for bounces (and an `MX` record for the bounce domain).
6. **Reputation**: a new IP address starts without one. Warm up (`Sending:WarmupEnabled`), send wanted mail, watch the complaint rate; blocklists and mailbox providers decide, not EggMail.
7. **For DNS-01 with Cloudflare**: the zone of `EGGMAIL_HOSTNAME` must be in Cloudflare and the token needs Zone:Read and the DNS edit permission for that zone (a token restricted to that one zone is enough). A line end or blanks around the token (an environment variable, a file) are ignored; a token with blanks inside or non-ASCII characters stops the start with a message that does not repeat it. Cloudflare errors are shown with their code and message in the ACME renewals of the admin view (`could not look up the zone (HTTP 403, 9109: Invalid access token)`), and rate limits and server errors are retried three times within seconds before the order counts as failed.

## Configuration

Settings come from (highest precedence first): command line, environment variables, the bootstrap file in the data directory (`bootstrap.json`, written by a backend switch; the directory is `--Sqlite:DataDirectory` on the command line, else `Sqlite__DataDirectory`, else `/data`), `appsettings.json` next to the executable (`/app/appsettings.json` in the image; mount one there), the global settings saved through the dashboard (`/admin/settings`, stored in the database), built-in defaults. Environment variables use `__` for nesting (`Delivery__RemotePort=25`). Values supplied by the deployment cannot be edited in the dashboard. A value of the wrong type (`Smtp__MaxRecipients=many`) or out of range stops the start with a message naming the key; a saved dashboard setting that does not validate is ignored with a warning.

Formats: durations are `[d.]hh:mm:ss` (`00:00:30`, `2.00:00:00`); sizes are bytes; lists are indexed (`Acme__Domains__0=a.example`) or, for the lists marked *list*, one value with entries separated by commas.

The tables below list every key; the test `ConfigurationDocumentationTests` fails when a key the code reads is missing here, or a key named here is not read.

### General, storage and retention

| Key | Default | Meaning |
|---|---|---|
| `Hostname` | machine name | Name in SMTP greetings, `Received` headers and EHLO; should match the PTR record of the sending IP |
| `Startup:RequireUnicodeSupport` | true | Refuse to run `serve`, `migrate-db`, `migrate-storage`, `admin`, `domains` and `secrets` when the Unicode self-test fails (see "Unicode support" below); `false` only logs a warning |
| `Storage:Backend` | `Sqlite` | `Sqlite` or `Postgres` (same image) |
| `Sqlite:DataDirectory` | `/data` | Where the database files live (mount a volume here) |
| `Sqlite:SyncMode` | `Off` | `Off`, `Normal`, `Full` for queue and stats files. **`Off` is safe against a process kill but not against power loss or an OS crash**: files can corrupt and acknowledged mail can be lost. Use `Normal` or `Full`, or PostgreSQL, if you need that |
| `Sqlite:ConfigSyncMode` | `Full` | Same for `config.db` (tenants, keys, certificates) |
| `Sqlite:QueuePersistence` | `Persistent` | `Memory` keeps the queue only in memory (a restart loses queued mail; the dashboard warns) |
| `Sqlite:QuickCheck` | true | Run `PRAGMA quick_check` at start; `false` runs the slower full `integrity_check` |
| `Sqlite:StatsFlushInterval` | `00:00:10` | How often the in-memory statistics are written; a crash loses at most this window. `00:00:00` disables the timer |
| `Sqlite:RetentionDeleteBatchSize` | 5000 | Rows per batched retention `DELETE` |
| `Sqlite:RetentionDeletePause` | `00:00:00.020` | Pause between those batches so intake stays responsive |
| `Sqlite:PressureQueueDepth` | 1000 | Writer queue depth (commands waiting for one file's writer) the advisory storage-pressure indicator counts as deep |
| `Sqlite:PressureQueueDuration` | `00:05:00` | How long a writer queue must stay that deep, without a break, before the indicator says the thresholds are exceeded |
| `Sqlite:PressureCommitP99` | `00:00:00.100` | p99 commit latency over `Sqlite:PressureWindow` above which the indicator says the thresholds are exceeded (at least 20 commits of one file in the window) |
| `Sqlite:PressureWindow` | `00:05:00` | How far back the commit p99 looks (at most the last 1,024 commits of each file) |
| `Storage:Postgres:OwnerConnectionString` | none | Owner role: runs migrations and partition DDL |
| `Storage:Postgres:RuntimeConnectionString` | none | Runtime role: normal work (required for PostgreSQL). With only one of the two set it serves both roles and health warns |
| `Storage:Postgres:ReadOnlyConnectionString` | none | Optional read-only role for the read queries of the dashboard and the API (message search, detail, events, statistics); must name a `Username` and point at the primary; the migration grants it `SELECT` on the history and statistics tables only. Without it those queries use the runtime role |
| `Storage:Postgres:ReadOnlyStatementTimeoutSeconds` | 5 | `statement_timeout` of the read-only connections; a query that runs longer is cancelled and answered `503 query_too_slow` |
| `Storage:Postgres:ReadOnlyIdleInTransactionTimeoutSeconds` | 10 | `idle_in_transaction_session_timeout` of the read-only connections |
| `Storage:Postgres:ReadOnlyMaxPoolSize` | 8 | Connection pool of the read-only role |
| `Storage:Postgres:MaxPoolSize` | 32 | Connection pool of the runtime role (the owner role has a small pool of its own) |
| `Storage:Postgres:PressureWindow` | `00:05:00` | How far back the advisory storage-pressure indicator judges the runtime pool's samples (decision 109); between one and 4,096 sample intervals |
| `Storage:Postgres:PressureSampleInterval` | `00:00:05` | How often the runtime pool is sampled (waiting callers, connections in use, the limit); at least 1 second |
| `Storage:Postgres:PressureWaitingPercent` | 50 | Share of the samples in the window (1 to 100) that found a caller waiting for a connection, at or above which the indicator says the thresholds are exceeded (at least 20 samples, or half of what the window holds if that is fewer); any request that timed out waiting in the window says so too |
| `Storage:Postgres:PartitionsAheadDays` | 7 | Day partitions of the history tables created ahead by maintenance |
| `Storage:Postgres:StatsFlushInterval` | `00:00:10` | As `Sqlite:StatsFlushInterval` |
| `Storage:Postgres:RetentionDeleteBatchSize` | 5000 | Rows per batched `DELETE` (tables that are not day partitioned) |
| `Storage:Postgres:RetentionDeletePause` | `00:00:00.020` | Pause between those batches |
| `Storage:Postgres:CommandTimeoutSeconds` | 30 | Command timeout of the hot-path statements (a `Command Timeout` in the connection string wins) |
| `Mail:Database:Migrate` | `Auto` | `Auto` migrates the PostgreSQL schema at start (owner role); `Never` leaves it to `mta migrate-db` or the generated script |
| `History:Mode` | `Full` | `Full` keeps per-message history; `StatsOnly` keeps aggregates only |
| `History:RecentEvents` | 1000 | Size of the content-free recent-events ring behind the dashboard's live view (both modes) |
| `Content:Mode` | `Retain` | `None` deletes message content at the final state |
| `Content:RetentionDays` | 7 | 6 to 30; message bodies kept for the dashboard and resend |
| `Content:StoreAttachments` | false | Default for keeping the raw message with its attachments (a tenant or a send can override it); has an effect only with `Content:AllowAttachmentStorage` |
| `Content:AllowAttachmentStorage` | false | Master switch: without it no attachment is ever stored |
| `Content:MaxStoredBodyBytes` | 262144 | Stored text/HTML bodies are truncated (and flagged) beyond this |
| `Content:StoreSubject` | true | `false` stores no subject (subjects can contain personal data) |
| `Retention:MetadataDays` | 30 | Per-message events; `0` keeps forever |
| `Stats:HourlyRetentionDays` | 30 | Hourly statistics; `0` keeps forever |
| `Stats:DailyRetentionDays` | 400 | Daily statistics; `0` keeps forever |
| `Retention:UsageDays` | 400 | The storage used per day ([api.md](api.md#storage-in-use-addition)); `0` keeps forever |
| `Stats:RecipientDomainTopNHourly` | 20 | Recipient domains kept per hour and sending domain; the rest is counted as `other` |
| `Stats:RecipientDomainTopNDaily` | 10 | The same for the daily rollup |
| `Stats:MaxSeriesPerHour` | 200000 | Cap on distinct statistic series in one hour; the overflow goes to `other` |
| `Queue:MaxLifetime` | `5.00:00:00` | After this a deferred delivery expires and bounces. Must be shorter than `Content:RetentionDays` while history is recorded |
| `Inbound:RetentionDays` | 7 | Days received mail (row and body) is kept when its domain sets no value; `0` keeps forever unless `Inbound:MaxRetentionDays` is set (see [Inbound mail](#inbound-mail)) |
| `Inbound:MaxRetentionDays` | 0 | **Ceiling:** the longest retention any domain gets. A domain's own value (and the default) is cut to it and "forever" becomes it; the API refuses a longer value. `0`: no ceiling |
| `Queue:MaxLifetimeDays` | 5 | The same in whole days: the form the dashboard's settings page stores. If both are set, `Queue:MaxLifetime` wins |
| `Mail:DefaultQuotaBytes` | 10737418240 | Size of a mailbox that sets none (10 GiB). Only an administrator or an admin key can give a mailbox more |
| `Mail:DailySendLimit` | 500 | Recipients a mailbox that sets no limit may write to in a day; `0`: it may not send |
| `Mail:DiscardedDays` | 30 | Days mail stays in Spam and Trash before it is deleted |
| `Mail:RemovalDays` | 60 | Days the server remembers which messages were removed, so a mail client that was offline that long still learns of it without loading the folder again |
| `Mail:ActivityDays` | 90 | Days the record of what AI agents did in a mailbox is kept |
| `Mail:ObjectDeleteDelayDays` | 14 | Days an object stays in the bucket after nothing uses it, so a database restored within that time still finds its mail |
| `ObjectStorage:Endpoint` | none | Address of an S3-compatible service (Cloudflare R2, Amazon S3, MinIO). Setting it turns [object storage](#object-storage-for-message-bodies) on |
| `ObjectStorage:Bucket` | none | Name of the bucket (required with an endpoint) |
| `ObjectStorage:Region` | `auto` | Region the requests are signed for: `auto` for R2, for example `eu-central-1` for Amazon S3 |
| `ObjectStorage:AccessKeyId` | none | Access key id (required with an endpoint) |
| `ObjectStorage:SecretAccessKey` | none | Secret access key; prefer the file |
| `ObjectStorage:SecretAccessKeyFile` | none | File holding it |
| `ObjectStorage:Prefix` | none | Path in the bucket this server keeps to, such as `mail/production`. Two installations never share one |
| `ObjectStorage:PathStyle` | true | `true` calls `endpoint/bucket/key`, `false` calls `bucket.endpoint/key` |
| `ObjectStorage:CacheBytes` | 1073741824 | Size of the encrypted disk cache of message bodies in `<data>/object-cache` (1 GiB); `0` turns it off |

### SMTP and delivery

| Key | Default | Meaning |
|---|---|---|
| `Smtp:Listeners:<name>:Port` | see below | Listener port (0 lets the system pick one) |
| `Smtp:Listeners:<name>:BindAddress` | `::` | IP address to bind |
| `Smtp:Listeners:<name>:Mode` | `StartTls` | `StartTls`, `Implicit` (TLS from the first byte) or `Plain` |
| `Smtp:Listeners:<name>:Role` | `Submission` | `Submission` (tenant mail, AUTH), `Bounce` (signed bounce addresses only) or `Inbound` (the MX receiver: bounce addresses and the domains tenants enabled). With `Inbound:Enabled` on, a listener of role `Bounce` is run as `Inbound` (the default `bounce` listener, container port 2526, is the port-25 listener); with it off, a listener set to `Inbound` is run as `Bounce`. Neither role offers AUTH or relays |
| `Smtp:Listeners:<name>:AuthRequired` | true | |
| `Smtp:Listeners:<name>:Enabled` | true | |
| `Smtp:Listeners:<name>:AllowInsecureAuth` | false | Allow AUTH without TLS (loopback or internal networks only) |
| `Smtp:MaxMessageSize` | 26214400 | Bytes (25 MiB); also the limit of a message sent through the API |
| `Smtp:MaxRecipients` | 50 | Recipients per message (1 to 1000); also the API limit |
| `Smtp:MaxConnections` | 2000 | Concurrent SMTP connections |
| `Smtp:MaxConnectionsPerIp` | 100 | Concurrent connections from one address |
| `Smtp:MaxInFlightBytes` | 536870912 | Message bytes the server holds in memory at once across all connections (512 MiB); beyond it a sender gets `452` and retries later |
| `Smtp:Chunking` | true | Advertise `CHUNKING`/`BDAT` |
| `Smtp:SmtpUtf8` | true | Advertise and accept `SMTPUTF8` |
| `Imap:Enabled` | true | Serve mail apps over IMAP |
| `Imap:Port` | 4993 | IMAP port, TLS from the first byte (0 lets the system pick one) |
| `Imap:BindAddress` | `::` | IP address to bind |
| `Imap:MaxConnections` | 5000 | Concurrent IMAP connections. An app keeps several open all day |
| `Imap:MaxConnectionsPerIp` | 200 | Concurrent connections from one address: a whole office can be behind one |
| `Imap:MaxInFlightBytes` | 268435456 | Memory for messages being read and stored over all connections (256 MiB); at least twice `Smtp:MaxMessageSize`. A connection waits or is told to retry when it is used up |
| `Imap:MaxInFlightBytesPerIp` | 134217728 | The same for one address (128 MiB) |
| `Imap:InactivityTimeout` | `00:30:00` | A connection without a command ends after this time (30 minutes to 24 hours) |
| `MailClients:Hostname` | `Hostname` | Name mail apps are told to connect to. Its certificate must cover it |
| `MailClients:ImapPort` | 993 | Port mail apps are told for IMAP: the published one, not `Imap:Port` |
| `MailClients:SubmissionPort` | 465 | Port mail apps are told for sending (TLS from the first byte): the published one |
| `Mcp:Enabled` | true | People may let an AI work with their mailbox ([AI access](#ai-access)) |
| `Mcp:AllowRegistration` | true | AI applications may register themselves when somebody connects one. Without it only applications that publish a client metadata document can sign in, and agent keys |
| `Import:Enabled` | true | People may copy their old mail into their mailbox ([Importing old mail](#importing-old-mail)) |
| `Import:MaxConcurrent` | 2 | Mail accounts one server process copies at once (1 to 20). Files do not count: they are copied while they arrive |
| `Import:AllowedNetworks` | none | Networks (CIDR, comma-separated) of mail servers that may be copied from although their address is not public, on any port. Without it only public addresses with port 993 or 143 are reached |
| `Import:Microsoft:ClientId` | none | Application (client) id of your app registration at Microsoft. Set it to offer importing from Outlook.com and Microsoft 365; needs `Dashboard:PublicUrl` |
| `Import:Microsoft:ClientSecret` | none | Secret of that app |
| `Import:Microsoft:ClientSecretFile` | none | File with the secret, instead of `Import:Microsoft:ClientSecret` |
| `Import:Microsoft:Tenant` | `common` | Whose accounts may sign in: `common`, `organizations`, `consumers`, a tenant id or a domain |
| `Gateway:Enabled` | false | Receive and send mail for servers without a public address ([Gateway](#gateway-for-servers-without-a-public-address)). Needs `Inbound:Enabled`, `Dashboard:PublicUrl` and a full host name |
| `Gateway:SharedDomain` | none | Verified domain on which anybody with an account here can get an address for their server. Use a domain of its own for this, not the one your company writes from |
| `Gateway:MaxServersPerPerson` | 5 | Servers one person can link (1 to 100) |
| `Gateway:DailySendLimit` | 100 | Recipients a linked server can write to in a day (UTC); 0 means it only receives |
| `Gateway:MaxHeldMegabytes` | 1024 | Mail kept for one server that is switched off. Beyond it senders get `452` and try again later |
| `Gateway:MaxOfflineDays` | 3 | After this many days without a sign of life, new mail for a server gets `451` until it is back (1 to 30) |
| `Gateway:MaxHeldDays` | 30 | Mail nobody fetched goes back to its sender after this many days (1 to 90) |
| `Delivery:BounceDomain` | none | Domain of signed bounce addresses (`b+token@...`). Needs an MX record pointing at this server's bounce listener (public port 25 → container 2526). Without it, bounces go to the original sender address |
| `Delivery:HeloName` | `Hostname` | EHLO name of outbound connections |
| `Delivery:Workers` | 8 × cores (min 32) | Concurrent delivery groups |
| `Delivery:ClaimBatchSize` | 100 | Deliveries claimed from the queue at once |
| `Delivery:ClaimLease` | `00:15:00` | A claimed delivery that is not reported back within this is handed out again (flagged `possible_duplicate`) |
| `Delivery:PollInterval` | `00:00:00.250` | How often an idle engine looks for due deliveries |
| `Delivery:MaxRecipientsPerTransaction` | 100 | Recipients of one destination domain sent in one SMTP transaction |
| `Delivery:PreferChunking` | false | Use `BDAT` when the remote server offers it |
| `Delivery:MaxIdleConnectionsPerTarget` | 2 | Idle outbound connections kept per destination for the next delivery (0 to 256; 256 idle in total). More concurrent deliveries to one destination than this reconnect (and handshake TLS) again and again; raise it towards `Delivery:Throttle:MaxConnections` to reuse more, at the price of more idle sockets to the same server |
| `Delivery:RetryDelays` | built-in ladder | Delays between retries (2 m, 5 m, 15 m, 30 m, 1 h, 2 h, 4 h); the last repeats |
| `Delivery:Throttle:MaxConnections` | 20 | Ceiling of concurrent connections to one destination domain |
| `Delivery:Throttle:MaxMessagesPerMinute` | 600 | Ceiling of messages per minute to one destination domain |
| `Delivery:Throttle:MaxMessagesPerConnection` | 100 | Messages sent over one outbound connection (direct MX or relay) before it is closed with `QUIT` instead of being kept for the next delivery; at least 1. A message counts once its data was sent, so a transaction whose recipients were all refused does not. Set it to a receiver's own limit when that receiver answers `421` to the next `MAIL` on a busy connection: otherwise that message waits for a retry (decision 117) |
| `Delivery:Throttle:InitialConnections` | 5 | Connections allowed at first; grows while the destination keeps accepting |
| `Delivery:Throttle:InitialMessagesPerMinute` | 120 | Messages per minute allowed at first; grows the same way |
| `Delivery:RemotePort` | 25 | Destination port for direct MX delivery; lab setups only |
| `Delivery:AllowPrivateMxAddresses` | false | Allow the MX hosts of recipient domains to resolve to loopback or internal-network addresses (private, link-local, CGNAT, unique-local); lab setups and deliveries to an internal mail server only |
| `Delivery:Relay:Address` | none | `host:port` of a relay (smarthost) kept as the relay route `configuration-relay` for every recipient domain, tried after direct delivery (`EGGMAIL_RELAY`; see [Relay routes and per-domain TLS](#relay-routes-and-per-domain-tls)) |
| `Delivery:Relay:User` | none | Login on that relay (needs a password) |
| `Delivery:Relay:Password` | none | Its password; prefer the file |
| `Delivery:Relay:PasswordFile` | none | File holding it |
| `Delivery:Relay:TlsMode` | `implicit` on port 465, else `verify` | `verify`, `implicit`, `required`, `starttls` or `none` (refused together with a login) |
| `Delivery:PublicSendingIp` | none | The address receiving servers see for our connections; reported as `sending-mta-ip` in TLS-RPT reports. Set it when EggMail is behind NAT or a proxy. Without it only a public local address of the connection is reported; private, loopback and link-local addresses are left out |
| `Dns:Servers` | system resolvers | Resolvers (IP with optional port) |
| `Dns:RequestDnssec` | true | Ask for DNSSEC records (needed for DANE) |
| `Dns:TrustAuthenticatedData` | false | Trust the AD bit; only behind a local validating resolver. With the default DANE never applies. `deploy/compose/compose.unbound.yaml` (Compose) and `deploy/kubernetes/components/unbound` (Kubernetes) add an Unbound sidecar and set `Dns:Servers`, `Dns:RequestDnssec` and this key together |
| `Sending:GlobalPerHour` | 0 | Most messages the server sends per UTC hour (0 = unlimited). Counters are written behind to the database: a restart resumes the hour (a crash loses the last 10 s of counting) |
| `Sending:GlobalPerDay` | 0 | The same per UTC day |
| `Sending:TenantPerHour` | 0 | Default cap per tenant and hour; a tenant setting `Sending:PerHour` overrides it |
| `Sending:TenantPerDay` | 0 | Default cap per tenant and day; tenant setting `Sending:PerDay` |
| `Sending:DomainPerHour` | 0 | Default cap per sending domain and hour |
| `Sending:DomainPerDay` | 0 | Default cap per sending domain and day |
| `Sending:WarmupEnabled` | false | Limit each sending domain by the warm-up ramp (50, 100, 200 ... a day) from the day it was added |

### Inbound mail

The receive path ([Inbound mail](#inbound-mail), design section 11). The limits are the operator's ceilings: each is the default and the most a tenant may set for a domain.

| Key | Default | Meaning |
|---|---|---|
| `Inbound:Enabled` | false | The master switch. Off, the port-25 listener only takes bounces. `GET /api/v1/capabilities` reports it as `inbound.enabled` |
| `Inbound:MaxMessageSize` | `Smtp:MaxMessageSize` | Largest inbound message, in bytes; advertised as `SIZE` on the port-25 listener. A domain can lower it |
| `Inbound:MaxRecipients` | 20 | Recipients per transaction (`452 4.5.3` above it) |
| `Inbound:MaxTransactionBytes` | 268435456 | The most one transaction may store: declared size (1 MiB assumed when none is declared) times the recipients, checked again with the actual size at the end of DATA (`452 4.5.3`) |
| `Inbound:MaxMessagesPerMinute` | 600 | Messages per minute for one domain (`450 4.7.1`); per process |
| `Inbound:MaxMessagesPerMinutePerRemote` | 60 | Messages per minute from one client address (an IPv6 /64) for one domain; per process |
| `Inbound:MaxStoredBytesPerDomain` | 2147483648 | Body bytes kept for one domain, each recipient's copy counted; at the limit `452 4.2.2`. `0` is unlimited |
| `Inbound:MaxStoredBytesPerTenant` | 10737418240 | The same for all domains of a tenant together. `0` is unlimited |
| `Inbound:MaxConnections` | 1000 | Connections the port-25 listener may hold at once. At most half of `Smtp:MaxConnections` is used whatever this says: the rest stays available to submission when anonymous senders open as many as they can |
| `Inbound:MaxInFlightBytes` | 268435456 | Bytes of messages the port-25 listener may be receiving at once, and the copies the receive path makes of them (reserved before they are made). At most half of `Smtp:MaxInFlightBytes` is used. Over it the sender gets `452`. **Sizing rule:** while it is handled a message takes about four times its size (the buffer it is received into, the copy the checks read, and one or two stamped copies), so this value, and the per-network share, must be at least **4.2 times the largest inbound message** (`Inbound:MaxMessageSize`, else `Smtp:MaxMessageSize`); the start refuses a configuration that is not (25 MiB messages need about 105 MiB) |
| `Inbound:MaxInFlightBytesPerRemote` | 0 | The share of that budget one client network (an IPv4 address or an IPv6 /64) may use. `0` derives it: 4.5 times the largest inbound message (at least 2 MiB). A value must follow the sizing rule above. The share is per client network, not per sender: all the senders behind one NAT address, or one /64, share one share, so a busy relay and a flood from the same network compete for the same bytes |
| `Inbound:MaxSessionDuration` | `00:10:00` | The longest an anonymous session lives, checked between commands (a message being received is finished): a client that keeps a connection open with NOOP or empty BDAT chunks is closed with `421 4.4.2` |
| `Inbound:CheckSpfForInternalClients` | false | Check SPF for clients with a private, loopback or link-local address. Off, SPF is not checked for them (behind source NAT the address is the NAT's, so a verdict would be wrong either way) and the blocklist is not asked about them; turn it on for a lab, or a network that really sends from such addresses |
| `Inbound:AuthenticationResultsId` | `Hostname` | The authserv-id of the `Authentication-Results` header added to received mail; a header of incoming mail that claims it is removed |
| `Inbound:Verification:Timeout` | `00:00:20` | Total time for SPF, DKIM, DMARC and ARC of one message; what did not finish is a `temperror` |
| `Inbound:Verification:MaxConcurrency` | 32 | Verifications at the same time; with none free the message gets `451 4.7.0` at once |
| `Inbound:Verification:MaxConcurrencyPerRemote` | 4 | Verifications at the same time for one IPv4 /24 or IPv6 /64 |
| `Inbound:Arc:TrustedSealers` | none | Domains (`d=` of the ARC-Seal) whose last seal may turn a DMARC failure into a pass for the decision, when the chain validates and that seal's own results show a pass for the From domain. Nothing is trusted by default: it is a decision about someone else's reputation. Comma, semicolon or space separated |
| `Inbound:Dnsbl:Zones` | none (off) | DNS blocklist zones asked about the connecting address, at most 8. **Every query discloses the addresses that connect to this server to the list operator.** EggMail ships and endorses no list; a wrong list rejects legitimate mail |
| `Inbound:Dnsbl:Action` | `Flag` | `Flag` adds `X-EggMail-Reputation: dnsbl=<zone>`; `Reject` refuses the first inbound recipient of a listed connection with `554 5.7.1` (bounce and SRS recipients are exempt) |
| `Inbound:Dnsbl:Timeout` | `00:00:02` | Time to wait for the lists; a list that does not answer is an error and never blocks |
| `Inbound:Srs:MaxAgeDays` | 21 | Days an SRS address of a forwarded message stays valid (a bounce to an older one is refused) |

### TLS, certificates and secrets

| Key | Default | Meaning |
|---|---|---|
| `Tls:CertificatePath` | none | Optional file override (for example cert-manager): PEM chain, or a PFX when `Tls:KeyPath` is empty. Wins over the database certificates for the same names |
| `Tls:KeyPath` | none | PEM private key of the override |
| `Tls:PfxPasswordFile` | none | File holding the PFX password |
| `Tls:PollInterval` | `00:00:30` | How often replicas look for a changed certificate (database and override files) |
| `Tls:ReportingEnabled` | true | Collect outbound TLS results and send daily TLS-RPT reports (RFC 8460) to domains that ask |
| `Tls:ReportContact` | `postmaster@<Hostname>` | Contact in the reports |
| `Acme:Enabled` | false | Get and renew a certificate from an ACME CA (Let's Encrypt by default) automatically; with `Hostname` and `Acme:Email` set that is all it takes (HTTP-01 on port 80). Verified against the Pebble test CA in CI, not yet against a production CA; see [TLS certificates and ACME](#tls-certificates-and-acme) |
| `Acme:Email` | none | Contact for the ACME account (some CAs, such as ZeroSSL, require it) |
| `Acme:Domains` | the `Hostname` | *List.* Names for the certificate renewed from configuration. Wildcard names (`*.example.com`) need DNS-01. Internationalized names are sent in their ASCII (`xn--`) form. Certificates requested through the API are renewed as well |
| `Acme:Challenge` | `Auto` | `Auto`: DNS-01 when a Cloudflare token is configured, otherwise HTTP-01. `Http01`: HTTP-01 on the built-in listener (no DNS access needed). `Dns01`: DNS-01 through the DNS provider (needs the token; wildcards; no inbound port) |
| `Acme:Http01ListenPort` | 80 | HTTP-01: the port of the built-in challenge listener. The CA always connects to port 80 of the name, so leave it at 80 or map port 80 to this one (container, load balancer). It answers `GET /.well-known/acme-challenge/<token>` and nothing else |
| `Acme:Http01BindAddress` | `::` | HTTP-01: the address of that listener (`::` is every IPv4 and IPv6 address) |
| `Acme:Directory` | Let's Encrypt production | The CA by name (`LetsEncrypt`, `LetsEncryptStaging`, `ZeroSsl`) or the ACME directory URL of any CA. Wins over `Acme:DirectoryUrl` when set. Use `LetsEncryptStaging` while testing |
| `Acme:DirectoryUrl` | Let's Encrypt production | The same as a URL only (kept for compatibility; prefer `Acme:Directory`) |
| `Acme:EabKeyId` | none | External account binding (needed by ZeroSSL and some other CAs, not by Let's Encrypt): the key identifier the CA gave you. Used when the account is registered |
| `Acme:EabHmacKey` | none | The base64url HMAC key of the binding (prefer the file form) |
| `Acme:EabHmacKeyFile` | none | File holding that key |
| `Acme:CertificateName` | `default` | Name of that certificate in the database |
| `Acme:DnsProvider` | `Cloudflare` | The only provider so far (used by DNS-01) |
| `Acme:CloudflareApiToken` | none | DNS-01: API token with DNS edit rights (prefer the file form). Its presence selects DNS-01 under `Acme:Challenge=Auto` |
| `Acme:CloudflareApiTokenFile` | none | File holding that token |
| `Acme:PropagationDelay` | `00:00:30` | DNS-01: wait after publishing the challenge record (HTTP-01 has no propagation) |
| `Acme:RenewAtRemainingFraction` | 0.3333 | Renew when this fraction of the lifetime remains (between 0 and 1); used when the CA gives no renewal information |
| `Acme:UseRenewalInfo` | true | Ask the CA when to renew (ACME Renewal Information, RFC 9773) and follow its suggested window; falls back to the lifetime rule when the CA has none or fails |
| `Acme:CheckInterval` | `01:00:00` | How often the renewal service looks |
| `Secrets:KeyProtection` | `None` | `Certificate` (with `Secrets:CertificatePath`) or `Kms` (see "Protecting the key ring" below) for production. `None` stores the key ring unprotected and logs a warning |
| `Secrets:CertificatePath` | none | PFX that protects the Data Protection key ring (deployment configuration, never in the database) |
| `Secrets:CertificatePasswordFile` | none | File holding its password |
| `Secrets:KmsProvider` | `LocalKey` | With `Kms`: the key service that wraps the key ring. Only `LocalKey` is built in |
| `Secrets:KmsKeyFile` | none | `LocalKey`: file with the 32-byte wrapping key (base64, hex or raw). A mounted secret; preferred |
| `Secrets:KmsKey` | none | `LocalKey`: the same key as base64 or hex in a value, for platforms that only pass environment variables |
| `Secrets:VerpKeyRotationDays` | `90` | Days a VERP signing key (bounce addresses; the SRS and forward hop-marker keys derive from it) signs before a new one replaces it; `0` turns rotation off, otherwise 7 to 365. A new key signs an hour after it is created, the old one is retired an hour later and deleted after `max(14, Inbound:Srs:MaxAgeDays) + 1` days. The start is refused when the keys held at once would not fit in the 16 ids a bounce address can name (a short period with a long `Inbound:Srs:MaxAgeDays`). Decision 110 |

### HTTP API and dashboard

| Key | Default | Meaning |
|---|---|---|
| `Dashboard:BindAddress` | `::` | IP address of the HTTP and HTTPS listeners |
| `Dashboard:HttpPort` | 8080 | Plain HTTP (probes, internal) |
| `Dashboard:HttpsPort` | 8443 | HTTPS with the certificate store; TLS 1.2 minimum, 1.3 on |
| `Dashboard:HttpsEnabled` | true | |
| `Dashboard:PublicUrl` | none | The address people open this server at, such as `https://mail.example.com`, without a path. Needed for signing in through another service, which sends the browser back to it |
| `Dashboard:TrustedProxies` | none | Networks of the reverse proxies in front of the HTTP listeners, such as `10.42.0.0/16`. From them, and only from them, the server takes the visitor's address from `X-Forwarded-For` and whether the visitor used HTTPS from `X-Forwarded-Proto` ([Behind a reverse proxy](#behind-a-reverse-proxy)) |
| `Oidc:Issuer` | none | The OpenID Connect service people can sign in with, exactly as it names itself (`https`). See [Signing in through another service](#signing-in-through-another-service) |
| `Oidc:ClientId` | none | The id this server has at that service. Required with `Oidc:Issuer` |
| `Oidc:ClientSecret` | none | Its secret there. Leave it out for a client without one. Not together with the file |
| `Oidc:ClientSecretFile` | none | File holding that secret |
| `Oidc:Provider` | `oidc` | The short name of the service in the links of the users (`/admin/users/{id}/external-logins/{provider}`): lower case letters, digits and dashes. Changing it unlinks everybody |
| `Oidc:DisplayName` | `single sign-on` | The name on the sign-in button |
| `Dashboard:BootstrapAdminUser` | `admin` | User name created at start when no administrator exists |
| `Dashboard:BootstrapAdminPasswordFile` | none | File holding that user's password (see below) |
| `Dashboard:BootstrapAdminPassword` | none | That password itself, for platforms that only pass environment variables (prefer the file: it is visible to whoever can inspect the container). With neither this nor the file the server generates a password and prints it once. Not together with the file |
| `Api:MaxBodyBytes` | 1048576 | Largest JSON body of every endpoint except sending (checked while streaming) |
| `Api:MaxSendBodyBytes` | 41943040 | Largest JSON body of `POST /messages` and `/messages/raw` (40 MiB; attachments are base64). The server request limit follows it (at least 64 MiB) |
| `Api:MaxInFlightSendBytes` | 536870912 | Send-request bytes held in memory at once; beyond it the API answers `429` |
| `Api:MaxAttachments` | 50 | Attachments per message |
| `Api:MaxCustomHeaders` | 50 | Custom headers per message |
| `Api:MaxTags` | 10 | Tags per message |
| `Api:SessionLifetime` | `12:00:00` | Absolute lifetime of a dashboard session |
| `Api:SessionIdleTimeout` | `02:00:00` | A session unused for this long ends |
| `Api:RememberedSessionLifetime` | `30.00:00:00` | Lifetime of a session of a person who chose "Keep me signed in"; it does not end when it is unused. Never for administrators |
| `Api:CookieSecure` | `Auto` | `Auto` marks the session cookie `Secure` unless the request is plain HTTP from loopback; `Always`; `Never` |
| `Api:MaxDomainsPerTenant` | 200 | |
| `Api:MaxApiKeysPerTenant` | 100 | Active API keys |
| `Api:MaxSmtpCredentialsPerTenant` | 100 | |
| `Api:MaxWebhooksPerTenant` | 50 | |
| `Api:MaxInboundRoutesPerDomain` | 100 | Inbound routes per domain (never more than 100) |
| `Api:MaxMailboxesPerTenant` | 1000 | |
| `Api:MaxStatsRows` | 50000 | Rows one statistics query may return |
| `Api:MetricsAllowedNetworks` | loopback and private ranges | *List.* Networks (CIDR) allowed to read `/metrics`; it carries no credentials, so keep it off the public internet |
| `Api:AdminKeyAllowedNetworks` | loopback and private ranges | *List.* Networks (CIDR) an [admin key](#admin-keys-for-a-platform) is accepted from |
| `Api:AdminKeyPort` | none | A port of its own for admin keys (plain HTTP). When set, they are refused on every other port |
| `Platform:Events:Url` | none | Address the server tells about every tenant's domains and mailboxes (see [Admin keys for a platform](#admin-keys-for-a-platform)) |
| `Platform:Events:Secret` | none | Secret its calls are signed with: `whsec_` and at least 24 random bytes in base64; prefer the file |
| `Platform:Events:SecretFile` | none | File holding it |
| `Api:SpfInclude` | none | `include:` host suggested to customers in their SPF record (see [Sending domains](#sending-domains-and-their-dns-records)) |
| `Observability:MetricsEndpointEnabled` | true | Serve `/metrics`. Off also removes the Prometheus exporter itself (no meter listener of ours); OTLP is unaffected |
| `Observability:OtlpEndpoint` | none | OTLP endpoint, an `http://` or `https://` URL (for example `http://collector:4317`); `collector:4317` is refused at start. When set, metrics, traces and logs are exported there. Empty: no exporter, and no span is ever created |
| `Observability:OtlpProtocol` | `Grpc` | `Grpc` (port 4317) or `HttpProtobuf` (port 4318; EggMail appends `/v1/metrics`, `/v1/traces`, `/v1/logs`) |
| `Observability:TraceSampleRatio` | 0.1 | Share of messages whose trace is exported, 0 to 1. A message is traced completely or not at all |
| `Observability:QueueSampleSeconds` | 15 | Seconds between samples of the queue for the `mta_delivery_queue_*` gauges; `0` turns them off |
| `Webhooks:AllowHttp` | false | Allow plain `http` webhook endpoints (HTTPS only otherwise). Deliveries are made **directly**: `HTTP_PROXY`/`HTTPS_PROXY` are ignored on purpose, because the SSRF guard checks the address it connects to and through a proxy that is the proxy. The host needs outbound access to the receivers (in Kubernetes the NetworkPolicy allows TCP 443 to the public Internet) |
| `Webhooks:Timeout` | `00:00:15` | One delivery attempt |
| `Webhooks:MaxConcurrency` | 32 | Concurrent webhook deliveries |
| `Webhooks:MaxConcurrencyPerEndpoint` | 4 | So one slow endpoint cannot take all workers |
| `Webhooks:BatchSize` | 64 | Deliveries claimed at once |
| `Webhooks:PollInterval` | `00:00:00.500` | |
| `Webhooks:Lease` | `00:02:00` | |
| `Webhooks:DisableAfter` | `5.00:00:00` | An endpoint failing for this long is disabled and the tenant notified (once: `IConfigStore.DisableWebhookEndpointAsync` reports whether the call switched it off, so attempts that fail side by side or on several replicas send one `webhook.endpoint.disabled` event) |
| `Webhooks:RetrySchedule` | 5 s, 5 m, 30 m, 2 h, 5 h, 10 h, 10 h | Delays after attempt 1, 2, ... |
| `Webhooks:ThrottleExtraDelay` | `00:01:00` | Extra delay when the receiver answers 429/502/504 |
| `Webhooks:MaxResponseSnippetBytes` | 1024 | Response bytes kept in the attempt log |
| `Webhooks:UserAgent` | `EggMail-Webhooks/1.0` | |
| `Webhooks:OutboxRetentionDays` | 7 | Finished deliveries; `0` keeps forever |
| `Webhooks:AttemptLogDays` | 7 | Attempt log; `0` keeps forever |

### Inbound mail

Server defaults for the domains that receive mail; a domain's own settings override them (see [Inbound mail](#inbound-mail)).

| Key | Default | Meaning |
|---|---|---|
| `Inbound:MaxMessageSize` | `Smtp:MaxMessageSize` | **Ceiling and default:** largest inbound message in bytes; a domain can lower it, never raise it |
| `Inbound:MaxMessagesPerMinute` | 600 | **Ceiling and default:** messages per minute accepted for one domain |
| `Inbound:MaxMessagesPerMinutePerRemote` | 60 | **Ceiling and default:** messages per minute accepted from one client address (an IPv6 /64) for one domain |
| `Inbound:MaxStoredBytesPerDomain` | 2147483648 | **Ceiling and default:** message bytes kept for one domain, each recipient's copy counted; at the limit new mail is refused with `452 4.2.2`; `0` is unlimited (a finite ceiling also refuses "unlimited" in a domain's settings) |
| `Inbound:MaxStoredBytesPerTenant` | 10737418240 | Message bytes kept for all domains of one tenant together (a tenant cannot multiply the per-domain limit by adding domains); `0` is unlimited |
| `Inbound:Enabled` | false | Master switch of inbound mail. Off, nothing is received and the route action runner **defers** whatever it finds (`inbound_disabled`), which counts against the retry ladder, so pending actions end `failed` after about 27 hours if it stays off. `GET /capabilities` reports it as `inbound.enabled` |
| `SpamFilter:Rspamd:Url` | none | Address of the normal worker of [rspamd](https://rspamd.com) (`http://rspamd:11333`). Set, every message for a mailbox is checked there before it is accepted; empty: no spam check (see [Mailboxes](#mailboxes)) |
| `SpamFilter:Rspamd:LearnUrl` | none | Address of its controller worker (`http://rspamd:11334`). Set, a message people move into or out of Spam teaches the filter |
| `SpamFilter:Rspamd:Password` | none | Password of the controller, when it asks for one; prefer the file |
| `SpamFilter:Rspamd:PasswordFile` | none | File holding it |
| `SpamFilter:Rspamd:Timeout` | `00:00:05` | Longest wait for one answer (at most 1 minute). Without an answer in that time the message is delivered unchecked |
| `Inbound:ApiBaseUrl` | none | Prefix of the attachment and raw-message paths in webhook payloads (`https://mail.example.com`); without it the payload carries the bare paths (`/api/v1/inbound/messages/<id>/raw`) and the receiver knows its server. An absolute `http(s)` URL without user information, query or fragment |
| `Inbound:Action:Concurrency` | 4 | Route actions (webhook, forward) carried out at the same time on this replica |
| `Inbound:Action:MaxConcurrencyPerTenant` | 2 | Of those, how many one tenant may use at once on this replica: a claim takes at most this many rows of a tenant and nothing of a tenant that has attempts in flight, so one tenant with a slow receiver and a large backlog cannot take every worker or hold claims while it waits |
| `Inbound:Action:PollInterval` | `00:00:01` | Wait before asking for work again when nothing is due (30 seconds at least while `Inbound:Enabled` is off) |
| `Inbound:Action:Lease` | `00:02:00` | How long a claimed action belongs to the replica that claimed it before another may take it over |
| `Inbound:Action:RetrySchedule` | 5 s, 5 m, 30 m, 2 h, 5 h, 10 h, 10 h | *List* of delays before attempt 2, 3, ...; an action has one attempt more than the list has delays (eight by default, about 27 hours); an empty list is the default ladder |
| `Inbound:Forward:MaxQueuedMessagesPerTenant` | 5000 | Forwarded messages of one tenant that may wait in the outbound queue (a message with several recipients counts once). Over the cap a forward waits on its retry ladder as `forward_backlog_full` and the message stays in the inbound store; `0` is no cap. The count and the insert are not one atomic step: the caps can be overshot by at most `Inbound:Action:MaxConcurrencyPerTenant` messages per replica for one tenant |
| `Inbound:Forward:MaxQueuedBytesPerTenant` | 1073741824 | Bytes of the forwarded messages of one tenant that may wait in the outbound queue; `0` is no cap |
| `Inbound:Forward:MaxQueuedMessagesPerDomain` | 1000 | Forwarded messages sent from one domain (the domain of the route) that may wait in the outbound queue, so one noisy domain cannot use the share of its tenant; `0` is no cap |
| `Inbound:Webhook:MaxTextBytes` | 262144 | The text part and the HTML part of the JSON webhook payload are each cut at this many bytes (`truncated: true`) |
| `Inbound:Webhook:MaxRawMessageBytes` | 10485760 | The largest message sent in the `raw_mime` webhook format; a bigger one fails at once with `too_large_for_raw_webhook` (use the `json` format or the download endpoint) |

### Sending domains and their DNS records

| Key | Default | Meaning |
|---|---|---|
| `Domains:Bootstrap` | none | *List* of domain names to register at start for the first tenant (in an environment variable `Domains__Bootstrap`; commas, semicolons or spaces separate several). Idempotent and safe with several replicas; a new domain gets its DKIM key and the DNS records to create are written to the log ([below](#adding-a-sending-domain-and-its-dns-records)). An entry that is not a domain name stops the start |
| `Domains:DmarcPolicy` | `none` | Policy of the suggested DMARC record: `none` (monitor only), `quarantine` or `reject` |
| `Domains:DmarcReportAddress` | `dmarc@{domain}` | E-mail address in the `rua` of the suggested DMARC record; `{domain}` stands for the sending domain. The address has to receive mail, and reports for a domain whose `rua` is on another domain are only sent if that domain publishes an authorization record (below). One address; `;`, `,`, white space and control characters stop the start, because the value is written into a DNS record |
| `Domains:TlsReportAddress` | `tls-rpt@{domain}` | Destination in the `rua` of the suggested TLS-RPT record: one e-mail address or one `https://` URL (same rules as above) |
| `Domains:MtaStsMode` | `Off` | `None`, `Testing` or `Enforce`: EggMail serves the MTA-STS policy file (`mode: none`, `testing` or `enforce`) of every registered domain and suggests the MTA-STS and TLS-RPT records. Global, not per domain. Needs a fully qualified `Hostname`. Read the warning [below](#mta-sts) first |
| `Domains:MtaStsMaxAge` | `7.00:00:00` | `max_age` of the served policy (1 minute to 31557600 seconds) |
| `Domains:MtaStsMx` | `Hostname` | *List.* The `mx:` lines of the served policy: fully qualified host names in lower case with no trailing dot; `*.example.net` is allowed, `*.*.example.net` is not. Anything else stops the start |

### Backups and backend switch

| Key | Default | Meaning |
|---|---|---|
| `Backup:Enabled` | true | Scheduled SQLite backups |
| `Backup:IntervalHours` | 24 | |
| `Backup:Keep` | 3 | Newest backups kept |
| `Backup:Directory` | `<data>/backups` | Put it on another disk than the data |
| `Switch:QuiesceTimeoutSeconds` | 30 | Seconds to wait for in-flight deliveries when a backend switch quiesces |
| `Switch:BundleDirectory` | `<data>/switch` (or the temp directory) | Where the admin API writes switch bundles |
| `SwitchTarget:*` | none | Overlay for the target of a backend switch, for example `SwitchTarget:Connections:<name>` (a named PostgreSQL connection) or `SwitchTarget:Storage:Postgres:RuntimeConnectionString`; the API never carries credentials |
| `SwitchSource:*` | none | The same for the store an instance was switched away from (rollback) |

Default listeners (container ports, publish them as 587, 465, 2525 and 25):

| Name | Port | Mode | Role |
|---|---|---|---|
| `submission` | 5587 | STARTTLS | submission, AUTH required |
| `submissions` | 4465 | implicit TLS | submission |
| `alternate` | 2525 | STARTTLS | submission |
| `bounce` | 2526 | STARTTLS offered | bounce: signed bounce addresses only, no AUTH |
| `alternate-587`, `alternate-465` | 2587, 2465 | | off by default |

A listener named in configuration replaces the default of the same name member by member (`Smtp__Listeners__submission__Port=587`); a new name adds a listener.

## First administrator

When no administrator exists the server creates one at start, in this order of preference: the password in `Dashboard:BootstrapAdminPasswordFile` (a file, for example a mounted secret; `EGGMAIL_ADMIN_PASSWORD_FILE`), the password in `Dashboard:BootstrapAdminPassword` (`EGGMAIL_ADMIN_PASSWORD`; not together with the file), or, when neither is set, a **generated password printed once** ([Quick start](#quick-start-and-the-minimal-environment)). The user name is `Dashboard:BootstrapAdminUser` (`EGGMAIL_ADMIN_USER`, default `admin`). Passwords need 10 to 1,024 characters. A configured password that cannot be used (file unreadable or empty, too short, both forms set, the name already taken by a user who is not an administrator) stops the start with the reason, instead of starting a server nobody can sign in to. Several replicas on one PostgreSQL race harmlessly: exactly one creates the administrator, and only that one prints a generated password, so read the log of the replica that was started first on the empty database (or set `EGGMAIL_ADMIN_PASSWORD_FILE` on all of them).

Or, with the server stopped (SQLite allows one process per data directory), run `mta admin create --user NAME --password-file FILE` (`--role tenant --tenant SLUG` for a tenant user; the password can also come from `MTA_ADMIN_PASSWORD`, never from the command line).

A generated password is **temporary**: the first dashboard sign-in asks for a new one before anything else (`403 password_change_required` for every other call of that session). A password you set with `EGGMAIL_ADMIN_PASSWORD(_FILE)` is yours and is not marked. The mark lives in the stored hash, so no setting has to be remembered and any new password clears it.

### Lost password

Another administrator can **Reset password** in the dashboard. If there is none, create one from the command line. The image's entry point is `/app/mta`, so the arguments after the image name are the command; the name must be new (`rescue` here), and the password at least 10 characters:

```sh
# SQLite (the default): the server container must be stopped, one process owns the data directory
docker stop eggmail
docker run --rm -v eggmail-data:/data -e MTA_ADMIN_PASSWORD='a-new-password-1' ghcr.io/eggspot/eggmail:nightly admin create --user rescue
docker start eggmail

# PostgreSQL (EGGMAIL_DATABASE): the server can keep running; give the command the same database
docker run --rm -e EGGMAIL_DATABASE='Host=db;Database=eggmail;Username=eggmail;Password=...' -e MTA_ADMIN_PASSWORD='a-new-password-1' ghcr.io/eggspot/eggmail:nightly admin create --user rescue

# Docker Compose
docker compose stop eggmail && docker compose run --rm -e MTA_ADMIN_PASSWORD='a-new-password-1' eggmail admin create --user rescue && docker compose start eggmail
```

Sign in as `rescue`, then reset or delete the account whose password was lost. The first-start notice prints the SQLite form.


### Users while the server runs

Once one administrator exists, the others are made in the dashboard (**Users**, administrators only) or with the API (`POST /api/v1/admin/users`, [api.md](api.md#dashboard-users-role-admin-addition)): no restart and no stopped server are needed, on either backend. What to know:

- **Create** a user as an administrator or as a user of one active tenant. Leave the password empty and the server generates one (shown once; pass it on over a safe channel and ask the person to change it on the **Account** page). Names are not case sensitive.
- **Disable** a user (a leaver) and they are signed out at once and cannot sign in; **enable** brings the account back (the old sessions do not return). A role or tenant change also signs the user out. **Delete** removes the account.
- **Forgotten password:** an administrator resets it (**Reset password**, generated or chosen); all of that person's sessions end. If the only administrator forgot theirs, there is no one to reset it: stop the server and run `mta admin create` for a new administrator (SQLite), or use the bootstrap file when no administrator exists at all.
- **You cannot lock the installation out through the dashboard:** the last enabled administrator cannot be disabled, demoted or deleted (`409`, "only enabled administrator"). Create or enable a second administrator first. A disabled administrator does not count.
- **Own password:** the **Account** page (`POST /api/v1/me/password`) asks for the current password, signs the user's other sessions out and keeps the current one. Ten wrong attempts from one address or for one user name within 15 minutes lock that address or name out of sign-in, SMTP AUTH and this form alike (`429`, `Retry-After`).
- **Trail:** there is no audit table. Every user change writes one log line at information level, for example `Dashboard user updated: actor root, user 0192..., enabled=False role=tenant ...`, with no password or hash; keep the server log if you need to answer "who disabled this account".

## Admin keys for a platform

A product that offers mail to its own customers creates tenants, users, domains and mailboxes through the API with an **admin key** (`egma_...`). An administrator makes one with `POST /api/v1/admin/api-keys` ([api.md](api.md#admin-keys-role-admin-addition)) and gives it only the scopes the product uses.

- **Where it works.** An admin key serves every tenant, so it is accepted only from `Api:AdminKeyAllowedNetworks` (private networks by default) and never through a proxy (a request with `X-Forwarded-For` or `Forwarded` is refused). Set `Api:AdminKeyPort` to give it a port of its own, and publish that port inside the cluster only: then the public address refuses admin keys whatever a proxy does to the headers.
- **What it cannot do.** It never reaches settings, certificates, relay routes, TLS policies, the storage switch, maintenance or other keys, and it never sees or changes an administrator.
- **Mail in the product's own app.** An admin key never reads mail. The product asks for an access token of the person who is using its app (`POST /api/v1/admin/users/{id}/access-tokens`, scope `users`) and the app calls the [mail API](api.md#mail-addition) with it. A token opens the mail of that person only, for at most an hour. Whoever holds the scope `users` can make a token for every user of every tenant: treat that key like the mail itself. Each token made writes a log line with the key and the user, never the token.
- **Rotation.** Create a second key, switch the product to it, revoke the first (it stops at once).
- **Sizes and billing.** The platform sets how much a tenant may keep (`quotaBytes`, [api.md](api.md#admin-role-admin)) and reads with the scope `usage` what each tenant, domain and mailbox takes, now and at the end of each day ([api.md](api.md#storage-in-use-addition)).
- **Events.** With `Platform:Events:Url` and a secret the server posts a signed event there when the state of a domain changes, when mail reaches a mailbox, when a mailbox or all mailboxes of a tenant together are nearly full (90 %) and when a message of an AI waits for approval, for every tenant. The calls look like those of a tenant's webhook ([api.md](api.md#webhooks-webhooks-scope)) and are retried like them; they may go to a private address, and the endpoint is never switched off after failures.

  | Event | `data` |
  |---|---|
  | `domain.status.changed` | `tenant_id`, `tenant_external_id`, `domain_id`, `domain`, `status`, `previous_status`, `sending_paused` |
  | `mailbox.message.received` | `tenant_id`, `tenant_external_id`, `mailbox_id`, `mailbox_external_id`, `address`, `message_id`, `users` (`user_id`, `user_external_id`), `from_name`, `from_address`, `subject`, `snippet`, `unseen` |
  | `mailbox.quota.warning` | `tenant_id`, `tenant_external_id`, `mailbox_id`, `mailbox_external_id`, `address`, `used_bytes`, `quota_bytes`, `used_percent` |
  | `tenant.quota.warning` | `tenant_id`, `tenant_external_id`, `used_bytes`, `quota_bytes`, `used_percent` |
  | `mailbox.approval.requested` | `tenant_id`, `tenant_external_id`, `mailbox_id`, `mailbox_external_id`, `address`, `approval_id`, `draft_id`, `user_id`, `user_external_id`, `connection_name`, `subject` |

## Behind a reverse proxy

A proxy such as Traefik or nginx in front of the web pages and the API hides who is visiting: without the setting below every visitor has the address of the proxy, and ten wrong passwords from one of them lock everybody out of signing in.

- **Name the proxy.** Set `Dashboard:TrustedProxies` to the networks the proxy connects from, in Kubernetes usually the pod network. Only requests from those networks are believed. The client is the last address in `X-Forwarded-For` that is not itself a trusted proxy, so a visitor who sends the header themself gains nothing.
- **Keep the list small.** Anything that can connect from a listed network can claim to be any client. Keep other workloads out with a network policy, or list the address of the proxy alone.
- **HTTPS.** With TLS ended at the proxy, connect to the HTTP port (`Dashboard:HttpPort`) and let the proxy send `X-Forwarded-Proto`: the session cookie is then marked `Secure` and browsers are told to use HTTPS only.
- **Not through the proxy.** `/metrics` and admin keys are refused for every forwarded request, whoever the proxy is. `Forwarded` (RFC 7239) is not read.
- **Mail ports** see the address of whoever connects. A load balancer in front of them must keep the client address (in Kubernetes `externalTrafficPolicy: Local`), because the limits per address, SPF and the block lists need it.

## Signing in through another service

People can sign in to the dashboard and the webmail with an account they already have at an OpenID Connect service (Keycloak, Entra ID, Google Workspace, your own product).

1. Set `Dashboard:PublicUrl` to the address people use, for example `https://mail.example.com`.
2. Register this server at the service as a web application with the redirect address `https://mail.example.com/api/v1/session/oidc/callback`. The authorization code flow with PKCE is used, and only the scope `openid`.
3. Set `Oidc:Issuer`, `Oidc:ClientId` and `Oidc:ClientSecretFile`, and restart.
4. Link each person: `PUT /api/v1/admin/users/{id}/external-logins/oidc` with `{ "subject": "<their id at the service>" }`, by an administrator or a platform with an [admin key](#admin-keys-for-a-platform). Nobody is created or linked by signing in, and an email address in the token is ignored: whoever can choose an address at the service could otherwise take over a mailbox here.

A link that opens the webmail signed in is `https://mail.example.com/api/v1/session/oidc?returnTo=/mail/`: a person who is already signed in at the service passes straight through. Signing out here ends the session of this server only.

The service is asked for its description and keys at the first sign-in and then once an hour, or when a token names a key that is not known yet. While it is down nobody can start signing in this way, running sessions and password sign-in keep working, and the log says what failed.

## Adding a sending domain and its DNS records

A domain can send once EggMail has found its **required** records in DNS. There are three ways to add one, and each ends at the same list of exact records to create:

1. **At start**, for a new installation: `Domains__Bootstrap=example.com` (or `--Domains:Bootstrap=example.com`; several names separated by commas). EggMail creates a tenant named `Default` when there is none, registers each domain that is missing in the oldest tenant, generates its DKIM key and **writes the DNS records to the log, once, when the domain is registered** (one log line per line of the zone file). Starting again changes nothing and prints nothing new; several replicas starting together register each domain once (a lease in the database, `domains-bootstrap`). A name another tenant has registered is left alone with a warning.
2. **In the dashboard**: Domains, enter the name, Add domain. The page of the domain shows everything below.
3. **With the API**: `POST /api/v1/domains` `{ "name": "example.com" }`; `GET /api/v1/domains/{id}/records` returns the records and the same text as a zone file ([api.md](api.md#domains-domains-scope)).

**Printing the records again:** `mta domains records example.com` writes the zone-file text to the standard output, and `mta domains check example.com` looks every record up in DNS and prints its status with what was found next to what is expected (it saves nothing). Both read the database, so with SQLite the server must be stopped (one process owns the data directory); while it runs, use the dashboard or `GET /api/v1/domains/{id}/records?format=zone`, which returns plain text, for example `curl -H "Authorization: Bearer $KEY" "$URL/api/v1/domains/$ID/records?format=zone"`.

### The records

For `example.com`, with `Hostname=mta.example.net`, `Delivery:BounceDomain=bounces.example.net`, `Delivery:PublicSendingIp=203.0.113.25` and `Domains:MtaStsMode=Testing`, the page, the API, the log and `mta domains records` give this (the DKIM key is shortened here; the real value is a 392 character key, written as two quoted strings because one string holds at most 255 characters):

```
; DNS records for example.com
; Required records decide whether the domain can send; recommended ones improve delivery and give you reports.
; SPF and DMARC are shown as comments: add them only if the domain has none, otherwise merge them into the record that exists (two SPF records break SPF).

; DKIM (required): Lets receivers verify that mail from this domain is signed by EggMail.
egg202610._domainkey.example.com. 3600 IN TXT "v=DKIM1; k=rsa; p=MIIBIjANBgkqhkiG9w0BAQEFAAOCAQ8AMIIBCgKCAQEA..." "...IDAQAB"

; Return-path (required): Makes bounce messages for this domain reach EggMail.
bounce.example.com. 3600 IN CNAME bounces.example.net.

; SPF (recommended): Authorizes this server to send for the domain. Keep a single SPF record per domain: merge this into an existing one.
; example.com. 3600 IN TXT "v=spf1 ip4:203.0.113.25 ~all"

; DMARC (recommended): Tells receivers what to do with mail that fails authentication and where to send reports. The default only monitors (p=none).
; _dmarc.example.com. 3600 IN TXT "v=DMARC1; p=none; rua=mailto:dmarc@example.com"

; TLS-RPT (recommended): Asks receivers to send daily TLS reports (RFC 8460) to the address in rua. Publish it only if this server receives the domain's mail.
_smtp._tls.example.com. 3600 IN TXT "v=TLSRPTv1; rua=mailto:tls-rpt@example.com"

; MTA-STS (recommended): Announces the MTA-STS policy that EggMail serves at https://mta-sts.example.com/.well-known/mta-sts.txt. The id changes when the policy changes. Publish it only if this server receives the domain's mail.
_mta-sts.example.com. 3600 IN TXT "v=STSv1; id=3f6c1d0a9b2e4f57"

; MTA-STS host (recommended): Must lead to this server (mta.example.net) so it can serve the policy over HTTPS; its certificate has to cover mta-sts.example.com.
mta-sts.example.com. 3600 IN CNAME mta.example.net.

; Bounce MX (recommended): Published once by the operator for all domains: delivers bounces for the bounce domain to this server (port 25 reaches the bounce listener).
; MX bounces.example.net -> 10 mta.example.net (published once by whoever runs EggMail, not in this zone)

; Reverse DNS (recommended): Advice: the reverse DNS of the sending IP should be this server's host name. It is set at whoever owns the IP address (your hosting provider), not in your zone.
; PTR 25.113.0.203.in-addr.arpa -> mta.example.net
```

| Record | What it does | Where it comes from |
|---|---|---|
| **DKIM** TXT `<selector>._domainkey.<domain>` (required) | receivers verify the signature EggMail adds | the domain's RSA-2048 key, generated when the domain is added; the selector is `egg<YYYYMM>` |
| **Return-path** CNAME `bounce.<domain>` (required when `Delivery:BounceDomain` is set) | bounces for the domain reach EggMail | `Delivery:BounceDomain` |
| **SPF** TXT on the domain | authorizes this server | `include:` of `Api:SpfInclude`, `ip4:`/`ip6:` of `Delivery:PublicSendingIp`, or else `a:` of `Hostname`; then `~all`. Nothing of these configured: no SPF record |
| **DMARC** TXT `_dmarc.<domain>` | policy and report address | `Domains:DmarcPolicy` (default `p=none`, monitoring only), `Domains:DmarcReportAddress` |
| **TLS-RPT** TXT `_smtp._tls.<domain>` | where receivers send TLS reports about mail to this domain (only with `Domains:MtaStsMode`) | `Domains:TlsReportAddress` |
| **MTA-STS** TXT `_mta-sts.<domain>` and CNAME `mta-sts.<domain>` | announce and locate the policy file (only with `Domains:MtaStsMode`) | the id is a hash of the policy file, so it changes exactly when the policy does; the CNAME points at `Hostname` |
| **Mail apps** SRV `_imaps._tcp.<domain>` and `_submissions._tcp.<domain>` | mail apps find the servers from the address alone (only while the domain receives mail here) | `MailClients:Hostname`, `MailClients:ImapPort`, `MailClients:SubmissionPort`; comments in the zone file, since the domain's mailboxes may be elsewhere |
| **Bounce MX** MX on the bounce domain | the receiving side of the return-path CNAME: bounces are delivered to this server | `Hostname`; one record for all domains, published once by whoever runs EggMail, not by each customer |
| **Reverse DNS** PTR | receivers compare the sending IP's reverse name with the EHLO name | advice only: it is set at whoever owns the IP address, so it is a comment in the zone file, not a line |

**The inbound MX** (`purpose` `inbound_mx`, `MX <domain> 10 <Hostname>`) is listed only while inbound mail is enabled for the domain; it is advice (the domain may keep another mail host), is a comment in the zone file (importing the file must never add a second set of MX records, which would split the domain's mail between two providers), and is checked against the preference: ok only when this server is among the MX hosts with the lowest preference number (the bounce MX keeps its looser check, any MX naming this server). Besides the record, the dashboard's inbound page says that `Hostname` needs an `A`/`AAAA` record, that port 25 must be reachable from the Internet, and that an MTA-STS policy of the domain has to list `Hostname` in its `mx:` lines (with `Domains:MtaStsMode` the served policy already does). A record that cannot be created in the customer's zone is a comment in the zone file instead of a line: the reverse DNS, and the bounce MX when the bounce domain is not inside the domain (with `Delivery:BounceDomain=bounces.example.com` the MX for `example.com` is a real line). **SPF and DMARC are comments in the zone file.** Most domains have both already, and a second record of either kind breaks it (two SPF records are a permanent error, two DMARC records are ignored), so importing the file must never add one: copy the value into the record that exists, or uncomment the line when the domain has none. When there is nothing to authorize (no `Api:SpfInclude`, no `Delivery:PublicSendingIp`, no fully qualified `Hostname`) no SPF record is suggested at all, because `v=spf1 ~all` authorizes nothing, and the file says so. **TLS-RPT and the two MTA-STS records appear only with `Domains:MtaStsMode`** (they concern mail the domain *receives*); their notes and the zone-file comments repeat that they are to be published only if this server receives the domain's mail.

Only the two required records decide whether the domain can send; everything else is recommended and never blocks sending. When `Hostname` is not a fully qualified name (the machine-name default), the bounce MX, the MTA-STS records and the reverse-DNS advice are left out because they would name a host nobody can reach.

**The bounce path.** Port 25 of the host (`Hostname`) has to reach the bounce listener (the listener named `bounce`, container port 2526 by default, `Smtp:Listeners:<name>:Port`), and the bounce domain's MX record has to name that host. Without the MX record no bounce, complaint report or delayed-delivery notice ever arrives. Which of the two names carries the envelope sender of outgoing mail (the shared bounce domain, or the verified `bounce.<domain>` of the sending domain) is a delivery matter, described in [components/delivery.md](components/delivery.md); the MX of the bounce domain is needed either way, because the per-domain CNAME leads to it.

**Reverse DNS.** Your sending IP needs a PTR record that matches `Hostname`, and outbound port 25 must not be blocked by your provider. `Delivery:PublicSendingIp` makes the check look at exactly that IP; without it EggMail looks up the addresses of `Hostname` and reverses each one. Deliverability work (IP reputation, warm-up, abuse handling) is operational and not done by the software.

### Check DNS and what the statuses mean

The **Check DNS** button of the domain page (`POST /api/v1/domains/{id}/verify`) looks every record up at once, stores the result, and shows for each record its status and, when it is not OK, what was found next to what is expected. At most one check per 30 seconds per domain; EggMail also re-checks on its own (every 90 seconds at first, then less often, daily once verified). The top of the page says **Ready to send** or **Not ready to send** and counts the published records ("Required records: 2 of 2 published. Recommended records: 3 of 4 published."). The count leaves out what the customer cannot publish in the domain's zone: the reverse DNS, and the operator's bounce MX when the bounce domain is outside the domain; those rows are still checked and shown.

| Status | Meaning |
|---|---|
| OK | found as expected. SPF is judged by what the record authorizes (RFC 7208 evaluation of the sending address: CIDR ranges, `include:`, `a:` and `mx` count), DMARC also by the record of the organizational domain for a subdomain, and a CNAME may lead through other names |
| Missing | nothing of that kind at the name |
| Invalid | a record exists but is malformed, or there are several where one is allowed (two SPF records make SPF fail; two DMARC records are ignored) |
| Mismatch | a well-formed record with another value: another DKIM key, another CNAME target, an SPF record without our mechanism, an older MTA-STS id, an MX or PTR naming another host |
| Pending | not looked up yet, or the DNS server did not answer (a DNS outage never changes a domain's state) |

DMARC and TLS-RPT accept any valid record: the policy and report address are the customer's to choose, so a stricter DMARC policy is OK. An SPF record that holds other senders is OK as long as it contains the mechanism EggMail asked for. DNS changes can take a while to spread; a record that was just published may show as missing for the length of its previous TTL. A check looks records up four at a time and gives each record 20 seconds; a record that does not answer in time is Pending. What DNS returned is kept per record up to 2,048 characters.

**Reports sent to another domain (RFC 7489 section 7.1).** If the `rua` address of the DMARC record is on a different domain than the sending domain (for example `Domains:DmarcReportAddress=reports@ops.example.net` for `example.com`), receivers send the reports only if `ops.example.net` publishes an authorization record: a TXT record `example.com._report._dmarc.ops.example.net` with the value `v=DMARC1`. EggMail does not create or check that record, because it belongs to the zone of the report address; without it the reports are silently dropped. TLS-RPT has no such rule.

### MTA-STS

MTA-STS (RFC 8461) protects mail **sent to** a domain: it tells other servers to deliver to your MX hosts only over verified TLS. EggMail is an outbound server, so this only makes sense for a domain whose MX records point at this server (for example a domain used only for sending and bounces). **Do not turn it on for a domain whose mail is received somewhere else** (Google Workspace, Microsoft 365, another MTA): in `Enforce` mode senders would refuse to deliver to your real MX hosts, and even in `Testing` the policy is wrong for that domain. Use `Domains:MtaStsMx` for the hosts that do receive the domain's mail, and `Testing` first. The switch is global: all registered domains get the policy.

With `Domains:MtaStsMode=Testing` or `Enforce`:

- EggMail answers `GET https://mta-sts.<domain>/.well-known/mta-sts.txt` itself, on the dashboard listeners, for every registered domain, with `version: STSv1`, the mode, one `mx:` line per `Domains:MtaStsMx` entry (default: `Hostname`) and `max_age:`. Any other path on a `mta-sts.<domain>` host, and the policy path of a domain that is not registered, is 404; the dashboard is not offered under that name.
- **`mta-sts.<domain>` must point at this server** (the CNAME shown on the domain page, to `Hostname`), and the HTTPS port 443 of that name must reach the HTTPS listener (container port 8443, `Dashboard:HttpsPort`).
- **The certificate must cover `mta-sts.<domain>`**: senders refuse a policy served with a certificate for another name. The listener presents the stored certificate that matches the requested name (or the default one); list `mta-sts.<domain>` in `Acme:Domains` (HTTP-01 proves it on port 80 like any other name, once the name points at this server; a `*.<domain>` wildcard needs DNS-01), or upload a certificate that has it ([TLS certificates and ACME](#tls-certificates-and-acme)). Until it does, the page shows the records as OK and senders still ignore the policy.
- **Turning it off properly.** Senders keep a policy until its `max_age` runs out (7 days by default; it can be up to a year), and an `enforce` policy keeps blocking delivery for that long if the file simply disappears. To retire MTA-STS, first set `Domains:MtaStsMode=None`: the served file says `mode: none`, the `_mta-sts` id changes (update the TXT record), senders fetch it and forget the old policy; keep it for at least the old `max_age`, and only then set `Off` and remove the records.
- Probes and the CA's HTTP-01 challenge (`/healthz`, `/readyz`, `/.well-known/acme-challenge/`) are answered on every host name, also on `mta-sts.<domain>`; nothing else of the dashboard is.
- The `id` in the `_mta-sts` TXT record is a hash of the policy file. When you change the mode, the max age or the `mx:` lines the id changes, and the domain page shows the record as **Mismatch** until the TXT record is updated to the new value.

### Bounce addresses and the return path

Once the return-path CNAME is verified, the envelope sender of the mail of that domain is `b+<token>@bounce.<domain>` instead of `b+<token>@<Delivery:BounceDomain>` (a domain whose CNAME is missing keeps using the shared bounce domain). Receivers check SPF against that name: the CNAME makes `bounce.<domain>` resolve the TXT record of your bounce domain, so publish **one SPF record at the bounce domain** that names your sending IP (`v=spf1 ip4:203.0.113.10 ~all`), and the check passes and aligns (relaxed) with the `From` domain, which is what makes DMARC pass through SPF as well as through DKIM. The MX of the bounce domain (`Delivery:BounceDomain` → `Hostname`) receives the bounces for both forms of address: a mail server resolving the MX of `bounce.<domain>` follows the CNAME. The bounce listener (port 25) accepts a valid token at the shared bounce domain, or at a registered domain's `bounce.<domain>` once that domain's CNAME is verified, and refuses everything else. Bounce addresses are bound to the destination domain of the message: a report (bounce or complaint) is acted on only for addresses in that domain (or the `Original-Recipient` it names), so someone who received one message cannot get another address suppressed by sending a forged report to the address in the `Return-Path`. Tokens issued before this binding existed keep working until they expire (14 days). **Rolling upgrade:** a replica of an older build cannot read the new bounce addresses and answers `550` for them, so run mixed versions only for the length of a rollout. When the receiving server offers DSN, EggMail sends the address it used as `ORCPT`, so a bounce for a forwarded address still names it (`Original-Recipient`); a report that names only a forwarding target is ignored and counted in `mta_bounce_reports_ignored_total`. A sending domain so long that `b+<token>@bounce.<domain>` would exceed 254 characters uses the shared bounce domain (a warning in the log).

**After a leak of the VERP key** (a copy of the database together with its Data Protection key ring, or a backup from before schema version 11): rotate at once with `POST /api/v1/admin/verp-keys/rotate` `{}` as an administrator (decision 111). A new key signs from then on and every old key is deleted, so addresses forged with a leaked key are refused; the price is that bounces, complaints and SRS bounces to mail sent before the rotation are refused too (up to 14 days of them, or `Inbound:Srs:MaxAgeDays` for SRS). Without a confirmed leak, `{ "oldKeys": "retire" }` replaces the key and keeps the old ones verifying until their addresses expire. The process that answers signs with the new key at once; other replicas on the same PostgreSQL database follow within 10 minutes (`otherReplicasBy` in the response, assuming their clocks agree), or at once when restarted. Until a replica has reloaded it still accepts addresses signed with the old keys (forged ones included), keeps signing with the old key (with `revoke`, bounces to those addresses are refused later) and refuses bounces to addresses the new key signed, so restart the replicas when the leak is confirmed. `GET /api/v1/admin/verp-keys` shows the keys and their state. The rotation is refused during a backend switch (except on a draining source).

## TLS certificates and ACME

Certificates live in the database and are served by SMTP (STARTTLS and implicit TLS) and by the dashboard/API HTTPS listener. A new instance starts with a self-signed certificate for `Hostname` (every start says so in the log and the dashboard flags it with a persistent banner; a certificate made for another host name, before `EGGMAIL_HOSTNAME` was set, is replaced by one for the new name, and one that expires within 30 days is replaced at the next start; any other certificate wins over it); import a certificate in the dashboard, mount one with `Tls:CertificatePath`/`KeyPath` (it takes precedence), or let EggMail order one.

**Built-in ACME** (`Acme:Enabled=true`) orders one certificate for `Acme:Domains` (the SMTP and dashboard host names; by default the `Hostname`) from the CA of `Acme:Directory`, Let's Encrypt production unless you say otherwise. The ACME account is created on the first order and kept (encrypted) in the database for that directory; it is part of a backend switch bundle. Email addresses given to the CA (`Acme:Email`) get no expiry notices from Let's Encrypt any more, so monitor expiry yourself.

**The two-setting start.** Set `Hostname=mail.example.com` and `Acme:Enabled=true` and `Acme:Email=you@example.com` (in a container: `Hostname`, `Acme__Enabled`, `Acme__Email`, or the short environment names of the deployment files) and publish port 80. The server starts with its self-signed certificate, asks Let's Encrypt for a real one over HTTP-01 within a minute, and renews it by itself. No DNS access is needed; the name only has to resolve to this server and the CA must be able to reach its port 80 from the internet.

* **HTTP-01** (the default without a DNS token). The CA fetches `http://<name>/.well-known/acme-challenge/<token>` and EggMail's **own tiny listener** answers it: it is a separate socket server (not the dashboard, not Kestrel) that serves exactly that path for a token an order is waiting for and refuses everything else (404, 405 or 400, no body, connection closed; at most 8 KiB of request head within 2 seconds, 5 seconds in all, 128 connections and 8 per client address), so port 80 never exposes the dashboard or API. It is bound only while ACME with HTTP-01 is enabled, on **every** replica (see below). `Acme:Http01ListenPort` is 80; the image runs as a non-root user, which Docker allows to bind port 80 (its default `net.ipv4.ip_unprivileged_port_start=0`); under Kubernetes or rootless Podman set `Acme__Http01ListenPort=8081` and publish or route port 80 to 8081 (`docker run -p 80:8081`, a Service with `targetPort: 8081`). Allow the CA's inbound connections to that port in your firewall and in the network policy.
* **DNS-01** (with `Acme:CloudflareApiToken` or `Acme:CloudflareApiTokenFile`, or `Acme:Challenge=Dns01`). Needs no inbound port; the only supported DNS provider is Cloudflare, with a token that has Zone:Read and DNS:Edit for the zone. Wildcard names work only with DNS-01 (RFC 8555): a wildcard in `Acme:Domains` without a DNS token is a configuration error at start, and a wildcard requested later through the API is a recorded failure that says so.
* **No port 80?** If the listener cannot bind its port (in use by another web server, not allowed), the server says so in the log (`ACME HTTP-01: ... already in use ...`, once, and again when the problem changes), no order is started (the CA is not asked, so no failed validation counts against the name), the failure is recorded, the listener tries again every minute and the order follows within five minutes of the port becoming free. Free the port, change `Acme:Http01ListenPort` and forward port 80 to it, or switch to DNS-01.
* **While there is no certificate** the self-signed certificate keeps serving SMTP and the dashboard, and the dashboard shows a banner: `acme_pending` while the first order is awaited, `acme_failing` (with the failure count, a category such as "the port for the HTTP-01 challenge could not be bound", "the CA could not validate the challenge" or "the CA could not be reached", and the time of the next attempt) while orders fail, in the capabilities warnings and `/readyz` like the other warnings. A failing **renewal** raises the same warning and says until when the current certificate is still good. Both clear as soon as a certificate is issued. Anybody who can read `/api/v1/capabilities` sees that text, so it holds a category and never the error: the full last error, with what the CA said, is in the server log and in the admin view (`GET /api/v1/admin/certificates/acme`, the dashboard's Certificates page, ACME renewals). `Acme:Directory` and `Acme:DirectoryUrl` are the same setting in two spellings (the name or URL form and the URL-only form; `Acme:Directory` wins when both are set); neither may contain credentials, a query string or a fragment.
* **Several replicas** share one certificate: only the replica holding the lease orders, but the CA connects to whichever replica the load balancer picks. Every replica therefore runs the listener, and the ordering replica publishes each token in the config store (`challenge_state_json` of the certificate's renewal row; removed when the order ends, ignored after two hours); a replica that did not order reads it from there (one read at most every 50 ms, whatever arrives on port 80). Route port 80 of the host name to all replicas (or any of them). A load balancer that terminates port 80 itself must forward `/.well-known/acme-challenge/` to them unchanged.
* **Other CAs and external account binding.** `Acme:Directory=ZeroSsl` (or any ACME directory URL) selects another CA. CAs that require external account binding refuse the registration without it: set `Acme:EabKeyId` and `Acme:EabHmacKey` or `Acme:EabHmacKeyFile` to what the CA's account page gives you (ZeroSSL: a key id and a base64url HMAC key); without them the failure says so. The binding is only used to register the account; it is stored once per directory like any account.

Renewal is checked hourly (`Acme:CheckInterval`). When the CA supports ACME Renewal Information (ARI; Let's Encrypt does) EggMail asks it when to renew and renews at a random time inside the window it suggests (when that time falls before the next hourly check), and never later than when a sixth of the lifetime is left. A window that has passed, for example after a revocation or an incident, means renew at the next check, but a certificate younger than a day (or a twentieth of its lifetime if longer; 4.5 days for 90 days) is never renewed on advice alone, so a CA that keeps saying "now" cannot make EggMail order at every check. The CA is asked about once per its `Retry-After` (between a minute and a day, 6 hours without one). After a server error or a network failure it is asked again after 5 minutes, doubling up to 6 hours; after any other error after 6 hours. A CA without ARI (asked again daily), an ARI request that fails, or `Acme:UseRenewalInfo=false` falls back to renewing when a third of the lifetime is left. The renewal order names the certificate it replaces. The last advice (window, chosen time, errors, failure count) is stored in the certificate's renewal row (`ari_json`) and logged; it is not shown in the API yet. A failed order, a DNS provider error, validation failure or an unreachable CA is recorded and retried after 10 minutes, then 20, 40, … up to 6 hours, or when the CA's refusal carried a longer `Retry-After` (a rate limit) after that, at most a day; the certificate in use keeps being served. What the CA sends is checked before it is stored: a certificate that is empty, cut off, for other names, for another key or already expired is a recorded failure like any other, with the old certificate still served. Status, failure count, last error and next attempt are in the admin API (`GET /api/v1/admin/certificates/acme`). With several replicas only one orders at a time (a lease row); the others pick the new certificate up from the database within `Tls:PollInterval` without a restart.

**Use the staging CA first.** Production Let's Encrypt rate-limits failed validations and new accounts. Set `Acme:Directory=LetsEncryptStaging`, check that a certificate is issued (it is not trusted by clients), then remove the setting (production is the default). Accounts are per directory, so switching the directory registers a second account; the existing certificate is not re-ordered until it is due or you request one (`POST /api/v1/admin/certificates/acme`).

What has been verified: the whole flow (order, HTTP-01 and DNS-01 validation, external account binding, finalize, encrypted storage, renewal, back-off, hot swap into SMTP and HTTPS) runs in CI against the Pebble test CA, which really connects to the built-in listener ([components/acme.md](components/acme.md)); the failures a CA or Cloudflare can cause (rate limits, bad nonces, damaged or wrong certificate chains, expired orders, validation that fails or never ends, accounts that went away, replicas racing for the lease) run in every build against a scriptable mock CA and a fake Cloudflare ([testing-offline-coverage.md](testing-offline-coverage.md) lists what that does and does not prove). What has not: a real CA (rate limits, CAA, the real validation from several vantage points), ZeroSSL's EAB, the real Cloudflare API (the provider is tested against a fake written from its documentation), real DNS propagation (`Acme:PropagationDelay` of 30 s is a guess; Let's Encrypt validates from several vantage points, so raise it if validation fails right after the records were created), and binding port 80 inside a real container as the non-root user.

Checklist for the first real-CA run, HTTP-01: a public host name whose A/AAAA record points to this server (the CA tries IPv6 first when there is an AAAA record, so make sure it works over both or has none), port 80 reachable from the internet and published to the container, outbound HTTPS to the CA, the staging run above. For DNS-01 instead: a domain whose zone is in Cloudflare and a host name inside it; the API token; outbound HTTPS to `api.cloudflare.com`. Afterwards verify from outside that the certificate is served on port 587/465 (`openssl s_client -starttls smtp -connect <host>:587 -servername <host>`) and on the dashboard port, with the intermediate certificate included.

## Backups and restore (SQLite)

Backups run while the server runs (`VACUUM INTO` per file) every `Backup:IntervalHours` into `<data>/backups/eggmail-backup-<UTC>/` (written as `….partial` and renamed when complete; leftovers of an interrupted backup are removed at the next check; a directory dated later than the clock is ignored and never deleted); the newest `Backup:Keep` are kept. Put `Backup:Directory` on another disk when possible and copy backups off the host.

To restore: stop EggMail, copy the files of one backup directory over the data directory (replace `config.db`, `queue.db`, `stats.db`, `history.db` together), start. The state returns to the moment of the backup; mail accepted since is lost. If a file is found corrupt at start (possible after power loss with `Sqlite:SyncMode=Off`) it is moved aside (quarantined), the instance starts with a fresh file, and a warning is shown. If `config.db` is quarantined the instance starts without tenants and keys: restore it from a backup. PostgreSQL: use `pg_dump` or your platform's backups.

## Object storage for message bodies

By default every message body is in the database. With a bucket of an S3-compatible service the bodies of mailbox mail, of received mail and of sent mail kept with its attachments move there, and the database keeps the rest: queue, folders, flags, search index and statistics.

```sh
ObjectStorage__Endpoint=https://<account>.r2.cloudflarestorage.com
ObjectStorage__Bucket=mail-bodies
ObjectStorage__AccessKeyId=<key id>
ObjectStorage__SecretAccessKeyFile=/run/secrets/object-storage-key
```

The key needs to read, write, delete and list objects in that bucket and nothing else.

- **Encrypted before it leaves the server.** Every object is sealed with AES-256-GCM under a key of this installation, made at the first start and replaced once a year (old keys stay, old objects stay readable). The keys are in the database, protected like the other secrets. **Without the database the bucket cannot be read**: back up the database.
- **The bucket may fail.** New bodies then stay in the database and move when the bucket works again; `/readyz` shows `object_storage_unavailable` meanwhile and stays ready. Reading a body that is only in the bucket answers `503 not_ready` until then, and an inbound webhook or forward waits and is tried again. An object that is gone answers `410 object_missing`.
- **One installation per bucket and prefix.** The server writes `eggmail-installation.json` under its prefix. A server that finds the file of another installation reads from the bucket but never writes or deletes there, and shows `object_storage_foreign`: give it a bucket or an `ObjectStorage:Prefix` of its own. A restored backup and an imported bundle are the same installation to it, so **never run a copy with the same object storage settings while the original still runs**: both would delete what the other needs.
- **Deleting.** An object is deleted `Mail:ObjectDeleteDelayDays` after nothing uses it, so a database restored from a backup of that age still finds its bodies. Once a day the server looks for objects no message uses (left by a crash or a backend switch) and gives them the same delay. Turn off lifecycle rules of the bucket that delete objects by age.
- **Switching between SQLite and PostgreSQL** moves the pointers, not the objects: configure the same bucket on both sides.
- **Turning it off** does not bring bodies back into the database. Keep the settings as long as mail that moved is needed.

## PostgreSQL roles

Three logins are supported (design section 4.3): the **owner** (migrations and partition DDL: `Storage:Postgres:OwnerConnectionString`), the **runtime** role (everything the application does: `Storage:Postgres:RuntimeConnectionString`), and an optional **read-only** role for the read queries of the dashboard and the API. To use the read-only role create it once, then restart (the start applies the grants, or run `mta migrate-db` when `Mail:Database:Migrate=Never`):

```sql
CREATE ROLE eggmail_ro LOGIN PASSWORD '...';
ALTER ROLE eggmail_ro CONNECTION LIMIT 8;                  -- matches Storage:Postgres:ReadOnlyMaxPoolSize
ALTER ROLE eggmail_ro SET statement_timeout = '5s';        -- optional: the application sets the same timeouts itself
REVOKE CREATE ON SCHEMA public FROM PUBLIC;                -- PostgreSQL before 15 lets everyone create tables in public (15 and later do not)
```

and set `Storage:Postgres:ReadOnlyConnectionString` to a connection string for it, pointing at the primary (not a replica: reads would lag the writes). The connections are also started `read-only` (`default_transaction_read_only=on`). The role can read the history and statistics tables and nothing else: no write, no secrets, no queue. If it cannot, or the password is wrong or the role does not exist, the start stops with the reason; later, an unusable or too privileged role shows as a health warning without taking the instance out of service. A query that runs past the timeout answers `503 query_too_slow`. Behind a pooler in transaction mode let the `options` startup parameter through (PgBouncer: `ignore_startup_parameters = options`).

## Monitoring

`/healthz` (liveness), `/readyz` (readiness and warnings) and `/metrics` (Prometheus text, loopback and private networks only, never behind a proxy header) are served by the HTTP layer. The same instruments go to OTLP when `Observability:OtlpEndpoint` is set. Prometheus names are below; in OTLP the names are the dotted forms (`mta.delivery.queue.depth`).

**Cost.** Counters and histograms are recorded where the work happens and cost a few nanoseconds; nothing queries the database when `/metrics` is scraped. The queue gauges read a sample that a background task refreshes every `Observability:QueueSampleSeconds` (each sample reads the whole queue table, so raise the interval on a very large queue); `mta_delivery_queue_sample_age_seconds` tells you when the sample is stale. Labels are small fixed sets (outcome, state, file, reason, certificate name): never a recipient, a message or a tenant, and a metric keeps at most 1000 label combinations.

| Metric | Type | Labels | Meaning |
|---|---|---|---|
| `mta_smtp_server_connections_total` | counter | none | Connections accepted |
| `mta_smtp_server_connections_refused_total` | counter | none | Connections refused by a limit or policy |
| `mta_smtp_server_sessions_active` | gauge | none | Open SMTP sessions |
| `mta_smtp_server_commands_total` | counter | none | SMTP commands processed |
| `mta_smtp_server_messages_total` | counter | none | Messages accepted (`250` after DATA) |
| `mta_smtp_server_messages_rejected_total` | counter | none | Messages refused after DATA |
| `mta_smtp_server_bytes_total` | counter | none | Message bytes accepted |
| `mta_smtp_server_transaction_duration_seconds` | histogram | none | Time from the end of DATA to the final reply: what a submitting client waits for, including the queue commit |
| `mta_smtp_server_protocol_errors_total` | counter | none | Protocol violations (bad syntax or sequence, smuggling attempts) |
| `mta_smtp_server_auth_failures_total` | counter | none | Failed AUTH attempts |
| `mta_smtp_server_tls_handshakes_total` | counter | none | Completed TLS handshakes on the listeners |
| `mta_smtp_server_tls_failures_total` | counter | none | Failed TLS handshakes on the listeners |
| `mta_imap_connections_total` | counter | none | IMAP connections accepted |
| `mta_imap_connections_refused_total` | counter | none | IMAP connections refused because a limit was reached |
| `mta_imap_sessions_active` | gauge | none | Open IMAP sessions of signed-in mail apps |
| `mta_imap_tls_failures_total` | counter | none | Failed TLS handshakes of IMAP connections |
| `mta_imap_auth_failures_total` | counter | none | Failed IMAP sign-in attempts |
| `mta_imap_commands_total` | counter | none | IMAP commands processed |
| `mta_imap_commands_bad_total` | counter | none | IMAP commands that were not understood |
| `mta_imap_messages_sent_total` | counter | none | Message contents sent to mail apps |
| `mta_imap_messages_appended_total` | counter | none | Messages stored by mail apps (sent copies, drafts, moved mail) |
| `mta_smtp_client_connections_total` | counter | none | Outbound connections established |
| `mta_smtp_client_pool_hits_total` | counter | none | Outbound connections reused from the pool |
| `mta_smtp_client_tls_handshakes_total` | counter | none | Completed outbound TLS handshakes |
| `mta_smtp_client_tls_failures_total` | counter | none | Failed outbound TLS handshakes |
| `mta_delivery_claimed_total` | counter | none | Deliveries leased from the queue |
| `mta_delivery_claim_duration_seconds` | histogram | `result` (`claimed`, `empty`) | One queue claim; `empty` is the idle poll |
| `mta_delivery_attempts_total` | counter | `outcome` (`delivered`, `deferred`, `failed`, `expired`, `suppressed`...) | Recipients finished or rescheduled by an attempt. Alert on a growing share of `deferred` |
| `mta_delivery_group_duration_seconds` | histogram | none | One delivery group (a message's recipients at one destination domain), claim to recorded result |
| `mta_delivery_record_duration_seconds` | histogram | none | Storing the results of one delivery transaction (queue update, history, statistics, webhook fan-out) |
| `mta_delivery_held_total` | counter | none | Deliveries held back by a local sending limit, destination throttle or a DKIM key that cannot be read (nothing was sent) |
| `mta_delivery_dkim_key_failures_total` | counter | none | DKIM keys that could not be read (one per failed load, at most about one per sending domain name per minute); the domain's mail is held. Alert on any increase |
| `mta_delivery_bounces_generated_total` | counter | none | Bounce messages generated |
| `mta_delivery_queue_depth` | gauge | `state` (`queued`, `deferred`, `leased`) | Deliveries in the queue: never tried, waiting for a retry, being delivered. Sampled in the background |
| `mta_delivery_queue_oldest_due_age_seconds` | gauge | none | How long the oldest due delivery has waited; 0 when nothing is overdue. Alert when it grows |
| `mta_delivery_queue_spool_size_bytes` | gauge | none | Bytes of queued message bodies |
| `mta_delivery_queue_sample_age_seconds` | gauge | none | Age of the last successful queue sample; the queue gauges are stale when this keeps growing |
| `mta_delivery_queue_sample_failures_total` | counter | none | Queue samples that failed (storage unavailable) |
| `mta_webhooks_claimed_total` | counter | none | Webhook outbox items picked up for delivery |
| `mta_webhooks_deliveries_total` | counter | `outcome` (`delivered`, `retry`, `failed`) | Webhook attempts: `retry` will be tried again, `failed` is final |
| `mta_webhooks_failures_total` | counter | `reason` (`timeout`, `connect_failed`, `ssrf_blocked`, `throttled`, `gone`, `redirect`, `http_4xx`, `http_5xx`, `endpoint_unavailable`, `secret_unreadable`, `other`) | Failed webhook attempts by cause |
| `mta_webhooks_delivery_duration_seconds` | histogram | none | One HTTP call to a receiver |
| `mta_webhooks_endpoints_disabled_total` | counter | none | Endpoints switched off after `410 Gone` or a continuous failure period |
| `mta_inbound_actions_total` | counter | `kind` (`webhook`, `forward`, `store`, `discard`: the kind of the route when the attempt ran), `outcome` (`done`, `retry`, `failed`) | Attempts at inbound route actions: `retry` goes to the next rung of the ladder (a deferral counts), `failed` is final |
| `mta_inbound_forward_loops_total` | counter | none | Forwards refused because the message had been forwarded by this server three times already (`loop_detected`) |
| `mta_inbound_forward_refused_total` | counter | `reason` | Forwards that were not queued, by reason: `unauthenticated_local_sender`, `unusable_from`, `forward_target_is_local`, `forward_backlog_full` (a retry), `invalid_forward_target`, `srs_failed`, `forward_key_conflict` |
| `mta_inbound_action_duration_seconds` | histogram | `kind` | Claim to recorded result of one attempt |
| `mta_inbound_actions` | gauge | `state` (`pending`, `failed`) | Inbound route actions waiting and given up, sampled while `Inbound:Enabled` is on: `pending` every 15 seconds from an indexed count, `failed` every 5 minutes (it has no index of its own). A growing `pending` is a receiver that does not answer, or `Inbound:Enabled` off; `failed` is what the tenants should retry |
| `mta_storage_sqlite_commit_duration_seconds` | histogram | `file` (`queue.db`, `stats.db`, `config.db`, `history.db`) | COMMIT of one writer transaction (`sqlite_commit_latency` in [benchmarks.md](benchmarks.md)); with `Sqlite:SyncMode=Full` this is the fsync |
| `mta_storage_sqlite_writer_batch_size` | histogram | `file` | Commands per committed transaction: how well the group commit batches (`sqlite_writer_batch_size`) |
| `mta_storage_sqlite_writer_batch_failures_total` | counter | `file` | Transactions that failed as a whole and were replayed command by command |
| `mta_storage_sqlite_writer_queue_depth` | gauge | `file` | Commands waiting for the writer right now (`sqlite_writer_queue_depth`) |
| `mta_storage_sqlite_wal_size_bytes` | gauge | `file` | Size of the write-ahead log |
| `mta_storage_sqlite_sync_off` | gauge | `file` | 1 for a file running with `synchronous=OFF`, else 0 (`sqlite_sync_off`) |
| `mta_storage_sqlite_quarantined` | gauge | `file` | 1 for a file that failed its start-up integrity check and was moved aside when this process started, else 0 |
| `mta_process_open_fds` | gauge | none | Open file descriptors (sockets and files), Linux only (no series elsewhere). Returns to its idle value when load stops; a climb is a leak |
| `mta_process_threads` | gauge | none | Operating-system threads of the process (not only the thread pool's) |
| `mta_bounce_reports_ignored_total` | counter | `kind` (`bounce`, `complaint`), `reason` (`outside_destination_domain`, `no_message_id`, `not_in_history`) | Reports that arrived under a valid bounce address and were not acted on (no suppression, no webhook): the address is outside the domain the bounce address was issued for, or, with `History:Mode=Full`, the report quotes no Message-ID or the history does not show the address as a recipient of the quoted message attempted in the hour the bounce address was issued (decisions 112 and 113). A trickle of `outside_destination_domain` is forwarded mail whose server does not return the Original-Recipient; a trickle of `not_in_history` can be `Retention:MetadataDays` shorter than the bounce address lifetime plus `Queue:MaxLifetime` (19 days by default; the server warns at start); a burst is somebody trying to get addresses suppressed |
| `mta_inbound_recipients_total` | counter | `outcome` (`accepted`, `mailbox`, `postmaster`, `srs_bounce`, `bounce`, `relay_denied`, `unknown_mailbox`, `rate_limited`, `too_many`, `mailbox_full`, `mailbox_suspended`, `domain_unverified`, `tenant_disabled`, `mixed_kinds`, `message_too_large`, `budget`, `dnsbl_rejected`, `unavailable`, `linked_server`, `linked_server_suspended`, `linked_server_offline`) | Recipients of the port-25 listener by what was done with them. Bounce and SRS recipients are counted too |
| `mta_inbound_messages_total` | counter | `outcome` (`accepted`, `rejected_dmarc`, `rejected_verification`, `rejected_spam`, `rejected_size`, `rejected_busy`, `rejected_other`) | Inbound messages that reached DATA, by outcome. `rejected_verification` is the `451` for an unsettled verdict under `reject` |
| `mta_inbound_bytes_total` | counter | none | Bytes of inbound messages accepted (one copy per message, not per recipient) |
| `mta_inbound_auth_total` | counter | `mechanism` (`spf`, `spf_helo`, `dkim`, `dmarc`, `arc`), `result` (`pass`, `fail`, `softfail`, `neutral`, `none`, `temperror`, `permerror`, `policy`) | Verification results of inbound messages |
| `mta_inbound_verification_duration_seconds` | histogram | none | Time the verification of one inbound message took (SPF, DKIM, DMARC and ARC together) |
| `mta_inbound_verification_slots_in_use` | gauge | none | Verification slots in use (`Inbound:Verification:MaxConcurrency`) |
| `mta_inbound_dnsbl_total` | counter | `result` (`hit`, `miss`, `error`) | Blocklist lookups; an answer in `127.255.255.0/24` ("your resolver is blocked") is an error, never a hit |
| `mta_inbound_config_age_seconds` | gauge | none | Age of the receive path's cached domains and routes; alert when it keeps growing |
| `mta_inbound_limiter_entries` | gauge | `limiter` (`domain`, `remote`) | Entries held by each rate limiter (bounded at 100,000) |
| `mta_inbound_limiter_evictions_total` | counter | `limiter` (`domain`, `remote`) | Entries a rate limiter dropped to stay within its bound; a growing `remote` count is a flood from many addresses |
| `mta_inbound_transactions_refused_total` | counter | `reason` (`mixed_kinds`, `budget`, `no_verification_slot`, `dmarc`, `verification_temperror`, `spam`, `spam_try_later`) | Inbound transactions refused as a whole |
| `mta_tls_certificate_expiry_seconds` | gauge | `name`, `source` | Seconds until each served certificate expires |
| `mta_tls_certificates` | gauge | none | Certificates served; an expired one is no longer served, so alert on 0 as well |
| `mta_backup_runs_total` | counter | `outcome` (`success`, `failed`) | Scheduled backup runs |
| `mta_backup_last_success_timestamp_seconds` | gauge | none | Unix time of the newest good backup (also after a restart, from the backups on disk); absent until there is one |
| `mta_objects_requests_total` | counter | `operation` (`put`, `get`, `delete`, `list`), `outcome` (`done`, `missing`, `refused`, `unavailable`) | Requests to the object storage |
| `mta_objects_request_duration_seconds` | histogram | `operation` | Duration of one of those requests, with its retries |
| `mta_objects_moved_total` | counter | `kind` (`retained`, `inbound`, `mail`) | Message bodies moved from the database to the bucket |
| `mta_objects_kept_in_database_total` | counter | none | Mailbox messages stored in the database at first because the bucket did not take them in time; they are moved later |
| `mta_objects_deleted_total` | counter | none | Objects deleted because nothing uses them any more |
| `mta_objects_cache_reads_total` | counter | `result` (`hit`, `miss`) | Message bodies looked up in the disk cache |
| `mta_objects_cache_size_bytes` | gauge | none | Size of the disk cache; absent without object storage |
| `mta_mailboxes_received_total` | counter | `folder` (`inbox`, `spam`) | Messages put into mailboxes, one per mailbox |
| `mta_mailboxes_sent_total` | counter | `outcome` (`queued`, `duplicate`, `refused`, `failed`) | Messages mailbox owners sent. `failed` is a problem of this server and should stay at zero |
| `mta_mailboxes_undelivered_notices_total` | counter | none | Notices about undelivered mail put into the mailboxes it was sent from |
| `mta_spam_checks_total` | counter | `result` (`clean`, `spam`, `refused`, `try_later`, `unavailable`) | Messages to mailboxes the spam filter looked at. `unavailable`: no verdict, the message was delivered without one |
| `mta_spam_check_duration_seconds` | histogram | none | Time the spam filter took to judge one message |
| `mta_spam_lessons_total` | counter | `kind` (`spam`, `ham`), `result` (`learned`, `failed`) | Messages taught to the spam filter |
| `mta_imports_messages_total` | counter | `outcome` (`copied`, `skipped`, `left_out`, `too_large`, `unreadable`) | Messages looked at by imports. `skipped`: the mailbox has it already, or it was marked as deleted |
| `mta_imports_finished_total` | counter | `source` (`imap`, `microsoft`, `file`), `outcome` (`completed`, `failed`) | Imports that ended. Those people cancelled are not counted |
| `mta_agents_tool_calls_total` | counter | `tool`, `outcome` (`done`, `refused`, `failed`) | Calls of AI connections. `refused`: the connection may not do that, or asked for something that is not there |
| `mta_agents_tokens_total` | counter | `outcome` (`issued`, `refused`, `reused`) | Access tokens asked for by AI applications. `reused`: a replaced refresh token came again, and the connection was ended |
| `mta_gateway_held_total` | counter | none | Messages accepted for linked servers, one for each address |
| `mta_gateway_handed_over_total` | counter | `outcome` (`stored`, `later`, `undeliverable`) | Messages a linked server answered for |
| `mta_gateway_given_up_total` | counter | `reason` (`expired`, `link_ended`) | Messages no linked server fetched, returned to their senders where the sender is proven |

With the PostgreSQL backend these are filled too. The `pool` label is `runtime` (the server's work), `owner` (migrations and partitions), `coordination` (what replicas share; a small pool of its own, so that a busy `runtime` pool cannot delay it) or `readonly` (when `Storage:Postgres:ReadOnlyConnectionString` is set). Saturation is `used` of `mta_storage_postgres_pool_connections` divided by `mta_storage_postgres_pool_max_connections`.

| Metric | Type | Labels | Meaning |
|---|---|---|---|
| `mta_storage_postgres_command_duration_seconds` | histogram | none | One round trip to PostgreSQL: a single command, or several sent together |
| `mta_storage_postgres_command_failures_total` | counter | none | Round trips that failed. Conflicts and deadlocks that were tried again are counted too |
| `mta_storage_postgres_pool_connections` | gauge | `pool`, `state` (`used`, `idle`) | Open connections by pool and state |
| `mta_storage_postgres_pool_max_connections` | gauge | `pool` | Most connections the pool may open (`Storage:Postgres:MaxPoolSize` for `runtime`) |
| `mta_storage_postgres_pool_waiting` | gauge | `pool` | Requests waiting for a free connection; above 0 for long means the pool is too small |
| `mta_storage_postgres_pool_timeouts_total` | counter | `pool` | Requests that gave up waiting for a connection |

The process and its telemetry (the soak test of [soak.md](soak.md) reads the first five):

| Metric | Type | Labels | Meaning |
|---|---|---|---|
| `mta_process_memory_resident_bytes` | gauge | none | Physical memory the process uses, Linux only (no series elsewhere) |
| `mta_process_cpu_time_seconds_total` | counter | `mode` (`user`, `system`) | Processor time the process has used, Linux only (no series elsewhere) |
| `mta_runtime_workers` | gauge | none | Threads that run the server's asynchronous work |
| `mta_runtime_tasks` | gauge | none | Asynchronous tasks that have not finished (connections, deliveries, background work). Returns to its idle value when load stops; a climb is a leak |
| `mta_runtime_tasks_waiting` | gauge | none | Tasks waiting in the shared queue for a worker thread; above 0 for long means the server needs more processor time |
| `mta_telemetry_export_failures_total` | counter | `signal` (`logs`, `metrics`, `traces`) | Exports to `Observability:OtlpEndpoint` that failed |
| `mta_telemetry_dropped_total` | counter | `signal` (`logs`, `traces`) | Log records and spans dropped because the collector did not keep up |
| `eggmail_exporter_dropped_series_total` | counter | none | Measurements refused because a metric reached its limit of label combinations; above 0 means some label is unbounded |

**What to alert on.**

- Queue backlog: `mta_delivery_queue_oldest_due_age_seconds` above a few minutes for more than a few scrapes, or `mta_delivery_queue_depth{state="queued"}` growing steadily. `mta_delivery_queue_sample_age_seconds` above a minute means both are stale.
- Repeated deferrals to one domain: the metrics carry no domain label (it is unbounded); the dashboard's per-domain statistics and the message events show which one. Alert on the `deferred` share of `mta_delivery_attempts_total`.
- Certificates: `mta_tls_certificate_expiry_seconds` below 14 days (ACME renews with a third of the lifetime left) or `mta_tls_certificates == 0`.
- Leaks over days: `mta_process_open_fds` and `mta_process_threads` should settle under constant load and return to their idle values when it stops; alert on a slope (for example `deriv(mta_process_open_fds[6h]) > 0` for a day). `mta_process_memory_resident_bytes` and `mta_runtime_tasks` should level off in the same way.
- Disk full on the SQLite backend: submissions are answered `452 4.3.1 Insufficient system storage` (clients retry; other storage failures are `451 4.3.0`) and the log has "the disk is full" at error level. Free space (or move `Sqlite:DataDirectory`) and intake resumes by itself; nothing needs a restart. Watch the free space of the volume yourself: the process does not export it.
- Durability warnings: `mta_storage_sqlite_sync_off == 1` when you did not choose `Sqlite:SyncMode=Off`, and `mta_storage_sqlite_quarantined == 1` (a file was found corrupt and replaced by an empty one; the evidence is in `<data>/quarantine/`).
- Backups: `mta_backup_runs_total{outcome="failed"}` increasing, or `time() - mta_backup_last_success_timestamp_seconds` above two backup intervals. The gauge exists from start when a backup is already on disk, and is absent on a fresh install until the first one: with backups enabled on SQLite also alert on `absent(mta_backup_last_success_timestamp_seconds)` for longer than the interval (a PostgreSQL deployment has no such series, since backups are the database's own).
- SQLite write pressure (advisory; switching backends is manual): `mta_storage_sqlite_writer_queue_depth{file="queue.db"}` high for minutes, or the p99 of `mta_storage_sqlite_commit_duration_seconds` above about 100 ms.
- PostgreSQL: `mta_storage_postgres_pool_waiting > 0` for minutes, `mta_storage_postgres_pool_timeouts_total` or `mta_storage_postgres_command_failures_total` increasing. The dashboard's advisory "Database connection pool" card judges the same waiting and timeout figures of the `runtime` pool over `Storage:Postgres:PressureWindow` (decision 109).

**Traces.** With `Observability:OtlpEndpoint` set, there is one trace per message and its trace id is the message id (the id in the `250 Queued as` reply and in the API): search your tracing backend for it. The spans are `mta.submit` (accepting the message into the queue), `mta.queue.wait` (acceptance to the first claim), `mta.delivery.attempt` (one per attempt and destination domain, with one event per recipient holding the outcome, SMTP code, enhanced code, MX host and whether TLS was used) and `mta.webhook.deliver` (one per webhook call; the message is found from the event's `message_id`). Nothing is stored for this: every span derives its trace from the message id, so a retry days later, or on another replica, joins the same trace. The spans hang under one shared parent id that is not itself exported, which tracing UIs show as a missing root. Only `Observability:TraceSampleRatio` of the messages are exported, chosen by message id, so a message is traced completely or not at all (a webhook span that is not about a message follows the ratio per span). Without an endpoint no span is created and nothing is allocated for tracing. A failed attempt's span status carries the enhanced status code (`5.1.1`) or `smtp <code>`, never the remote server's reply text, because that text echoes recipient addresses.

**What leaves the box over OTLP.** Treat the collector as part of your trust boundary.

- Span attributes: the message id, the tenant id (an opaque id, kept so a tenant's traces can be found when supporting them), the recipient count, message size, source (`Smtp`/`Api`), the attempt number, the **recipient domain** of each delivery attempt, the MX host name, SMTP and enhanced codes, the webhook event type and the HTTP status code. No recipient or sender address, subject, body, webhook URL or endpoint id is exported in spans. Webhook calls to your customers carry no `traceparent` or other trace header either.
- Metrics: labels are the small fixed sets in the tables. The one label that can contain a customer's name is the certificate `name` of `mta_tls_certificate_expiry_seconds` (`selfsigned:<hostname>:<thumbprint prefix>`, `default`, or the name given to an ACME or uploaded certificate, which may be a domain). A metric keeps at most 1000 label combinations, in `/metrics` and over OTLP alike; what is refused is counted in `eggmail_exporter_dropped_series_total`.
- Logs: the same records as the JSON console log, with their formatted message text (deliberately: raw templates are hard to read in a log backend). Log messages can contain recipient addresses and remote server error text, for example in delivery failures. If that must not leave the host, leave `Observability:OtlpEndpoint` empty and ship the JSON console log through your own pipeline, where you can filter it.

**Logs.** With an endpoint set, the structured log (the same records as the JSON console log) is exported over OTLP as well. Records written before the logging pipeline exists (configuration errors) are console only.

Alert also on the readiness warnings of `/readyz` (`sqlite_sync_off`, `sqlite_quarantined:<file>`, `queue_persistence_memory`), which carry the same facts as the gauges.

## Relay routes and per-domain TLS

**Direct delivery is the default.** Every message goes straight to the recipient's mail server on port 25. A relay (a smarthost or provider on 587, 465 or 2525) is an **opt-in fallback for the recipient domains you list**, for a network that blocks outbound port 25 or for a destination that only accepts mail from a known relay. It changes what the destination sees (the relay's IP, so SPF and the bounce path are the relay's business), which is why nothing is rerouted by default and the delivery history records the route of each delivery.

Manage both in the dashboard (administrators: **Relay routes**, **TLS policies**) or through the admin API ([api.md](api.md#relay-routes-and-tls-policies-role-admin-addition)). The one exception is a single relay from the deployment configuration (`EGGMAIL_RELAY` and the keys of the `Delivery:Relay:Address` family): the server keeps it as the route `configuration-relay`, updates its host, port, TLS mode and login from the configuration at every start and removes it when the configuration is gone; do not use that name for a route of your own. Both are server-wide, stored in the config part of the database (so they move with a backend switch) and reloaded by the delivery engine within 30 seconds on every replica, and at once on the replica that took the change.

* **A relay route** names the host, port, TLS mode, optional login, a priority and the recipient domains it carries (`example.com`; `*.example.com` for every subdomain at any depth, which does **not** include `example.com` itself, so list both to cover both; or `*`). With `sendingDomains` it carries only the mail of those sending domains, and becomes their only way out: that mail is never delivered directly. Order of attempts for all other mail: direct delivery, then the matching relays by priority. A connect timeout or refusal moves on to the next route; a 4xx, a TLS failure or a dropped connection is retried on the same route; a 5xx rejection is final and never sent through another route; a route that keeps failing to connect is skipped for a cooldown (circuit breaker) and tried again afterwards. To make a relay the only way out, list `*` and keep in mind that direct delivery is still tried first; there is no switch that disables direct delivery in the dashboard. A relay host is a host name, not an IP address (the engine resolves it in DNS). If the relay refuses the login (a rotated password, a mistyped one) the affected mail waits and is retried (`454 4.7.0 relay authentication failed`) instead of bouncing: fix the route and it goes out. **Mail sent through a relay is not covered by TLS policies, MTA-STS or DANE of the destination**; the dashboard and the API warn when an `encrypt` or `verify` policy overlaps a relay's domains.
* **The relay password** is encrypted with the same key ring as DKIM and webhook secrets (`Secrets:KeyProtection`) before it is stored, is never returned by the API or shown by the dashboard (only "password set"), and is not written to the log. To change it, type a new one; to drop it, "Remove the stored user name and password". Changing the host, port or TLS mode of a route that keeps its login needs the password typed again (a stored secret is never sent somewhere new on its own). Use TLS mode `verify` (STARTTLS, usually 587) or `implicit` (port 465) with a login: both validate the relay's certificate and host name. `required` only encrypts and `starttls` is opportunistic, so a password would go to whoever answers; the dashboard and the API warn, and `none` with a login is refused.
* **A TLS policy** sets the level for a recipient domain (exact name, `*.suffix` or `*`; the most specific pattern wins; no policy means `may`). `may`: TLS when the server offers it, any certificate. `encrypt`: TLS required, certificate not checked. `verify`: TLS required and the certificate must be valid for the MX name. A server that cannot satisfy `encrypt` or `verify` gets nothing: the mail is retried and finally bounces after `Queue:MaxLifetimeDays`, so set them for domains you have checked, and think twice before a strict `*`. `none` switches TLS off for those destinations and **also skips MTA-STS and DANE**, so it can send in plaintext to a destination that publishes an enforcing policy; use it only for a destination you know cannot do TLS. `none` for `*` (everything) needs an explicit acknowledgement in the form and in the API (`acknowledgeInsecure`), and every `none` is logged at warning level. `*.example.com` covers the subdomains of `example.com` and not `example.com`: add a policy for the bare domain as well. For all other levels, DANE (when `Dns:TrustAuthenticatedData` is on behind a validating resolver) and an enforcing MTA-STS policy of the destination still apply on top and win over the level.
* **Audit.** The API has no audit table. Each change writes one log line from `Mta.Host.Api.RoutingAdminApi` such as `Relay route office (...) updated by root: host smtp.relay.example:587, tlsMode verify, user relay-user, password set, ...` (never the password); ship the logs somewhere that keeps them if you need a trail.
* **Backups and bundles.** Routes and policies are in the config part: a SQLite or PostgreSQL backup has them, the relay password stays encrypted and needs the same key ring to be usable ([storage.md](components/storage.md)).

* **Concurrent changes.** An update reads the record, merges the request and writes it back: two administrators saving the same record at the same moment get last write wins on the whole record. Relay names are unique by a check before the write, not by an index.
* **Private addresses.** An MX host of a recipient domain that resolves to a loopback, reserved or internal-network address (private, link-local such as 169.254.169.254, CGNAT, unique-local) is not used unless `Delivery:AllowPrivateMxAddresses` is `true`, because whoever controls a domain controls its MX records and could aim the server at your internal mail servers (decision 101). A recipient domain whose mail hosts are all refused this way is not bounced: the mail is held with a temporary `451 4.4.4` that names the setting, logged as a warning, retried until it expires, and the recipient is not suppressed. Setting the switch to `true` re-admits **every** such address for **every** recipient domain (loopback and `169.254.169.254` included); to reach one internal mail server only, add a relay route for that domain instead (relay hosts may be on a private network). A relay host you chose may be on a private network; only loopback and reserved addresses are refused for it. The API warns when a relay host would be refused for this. Turning it on is for lab setups: it lets whoever can create relay routes (administrators) point mail, and a stored relay login, at services on the server's own host.
* **Upgrade note.** Earlier builds accepted any certificate for relay TLS modes `verify` and `implicit` (and nothing could create a route through the API, so only routes inserted straight into the database were affected). They now validate the chain and the host name: a route whose relay presents a self-signed or mismatching certificate stops carrying mail (retried, then expired) until the certificate is fixed or the mode is set to `required` (encryption without validation).

Not verified: delivery through a real relay provider (the engine tests use loopback servers, including STARTTLS with a self-signed certificate that `required` accepts and `verify` refuses).

## Inbound mail

Receiving mail for domains tenants enable is designed in [design.md section 11](design.md#11-inbound-mail) (decision 95); the storage is decision 96 and the receive path decision 103. With `Inbound:Enabled=true` the port-25 listener (container port 2526) is an MX receiver: it takes mail for the domains tenants enabled and verified, checks SPF, DKIM, DMARC and ARC, adds `Received` and `Authentication-Results`, and stores one copy per recipient as pending for its route. The route actions (webhook, forward, store, discard) are carried out by a worker pool per replica (see below). Mail is received only for domains with a matching enabled route (or `postmaster`).

- **Port 25.** Inbound mail arrives on the same listener as bounces: the container port 2526, published as 25 (`-p 25:2526`). The listener never relays: an unknown domain, a registered domain that is not inbound-enabled, or an address no route handles is refused at `RCPT` (`550 5.7.1` / `550 5.1.1`) and nothing is accepted and bounced later. It offers no AUTH. STARTTLS is offered, never required (a public MX that refuses plaintext loses mail); the TLS version is in the `Received` header and the stored message says whether TLS was used. To make capable senders use TLS publish MTA-STS ([MTA-STS](#mta-sts)).
- **MX records.** For each receiving domain the customer publishes `MX 10 <your host name>` (an `A`/`AAAA` record for the host name already exists for TLS). The domain must be verified (the DKIM record found), because an MX record pointing here proves nothing about who owns the domain. Replicas on PostgreSQL may all receive; the load balancer decides. A domain that stops being verified gets `450 4.2.1` (senders keep the mail) and so does a suspended tenant's.
- **The client address must reach the server.** SPF, the DNSBL and the per-remote limit use the address the sender connected from. Behind source NAT every sender looks like the NAT address: SPF passes or fails for the wrong reasons and one sender can use up everyone's per-remote budget. What works: `network_mode: host` (Compose) or `hostNetwork` with the port set to 25; a Kubernetes `Service` with `externalTrafficPolicy: Local`; a layer-4 load balancer that keeps the client address. What does not: `-p 25:2526` under **Docker Desktop** (macOS, Windows), the **rootless** engine and the **userland proxy** (`docker-proxy`, which a Linux host falls back to when it cannot do the NAT in the kernel; check with `docker info` and `iptables -t nat -S DOCKER`): they connect to the container from the gateway or loopback address. A default Docker engine on Linux keeps the address. The server cannot detect this at start; it **writes a warning once an hour** ("client addresses look internal; SPF and per-address limits are not meaningful behind NAT") when an inbound connection arrives from a private, loopback or link-local address on a listener that is not loopback-bound. An IPv4-mapped IPv6 address (`::ffff:a.b.c.d`) is treated as the IPv4 address everywhere, and an IPv6 client is limited by its /64. PROXY protocol support is an open question ([open-questions.md](open-questions.md)).
- **Classification of a recipient**, in this order: a signed bounce address (at the shared bounce domain, or at the verified return-path host `bounce.<domain>` of a registered domain; and `postmaster`/`abuse` at the shared bounce domain), an SRS address (`SRS0=...`, accepted only from the null sender with a valid hash and age, then verified and **dropped**: a bounce of a forward is never relayed), an inbound-enabled domain with a matching enabled route (or the implicit `postmaster`), and everything else is refused. Any other address in the bounce namespace is `550 5.1.1`. A transaction has one kind (bounce, SRS or inbound); a recipient of another kind gets `452 4.5.3` and the sender retries it separately. Bounce and SRS recipients are not subject to the inbound policies (DMARC reject, DNSBL, rate limits, quotas, suspended tenant): a DSN must always arrive.
- **What a sender can see.** `550 5.7.1 Relaying denied` (domain not served), `550 5.1.1 Mailbox unavailable` (no route), `450 4.2.1` (domain not verified or tenant suspended), `450 4.7.1` (rate limit), `452 4.5.3` (recipient cap, transaction budget, mixed kinds), `452 4.2.2` (stored-bytes limit), `552 5.3.4` (size), `554 5.4.6` (more than 25 `Received` headers), `554 5.6.0` (header section too large, or more than three From domains), `550 5.7.1 Rejected by the DMARC policy of <domain>` and `451 4.7.0` (see below), `451 4.7.0 Server busy` (no verification slot: looked at the start of DATA, taken after its end), `554 5.7.1 Listed by <zone>` (DNSBL under `Reject`), `451 4.3.0` (storage or configuration not available) and `452 4.3.1` (disk full).
- **Verification and DMARC.** SPF is checked for the MAIL FROM identity (the HELO name when the reverse-path is null) and for the HELO name (with smaller limits); DKIM for every signature (at most 5); DMARC for every From domain (the strictest outcome wins, so a second From header is no way around a policy); ARC up to 10 sets. One total timeout (`Inbound:Verification:Timeout`), a concurrency limit and **a DNS query budget per stage** (200 for the SPF check of the MAIL FROM identity, 30 for the HELO name, 20 for DKIM, 40 for ARC and 8 for DMARC, on top of the limits of the RFCs that the libraries enforce) bound the DNS work: the stages do not share a budget, so nothing the SPF record of a sender does can make the policy lookup of the From domain fail; a stage that does not finish is a `temperror` of that mechanism only, and DMARC still runs with what finished (it gets its own five seconds). A temporary failure keeps a DMARC failure from being counted only when it could have been the aligned pass: the SPF identity or the `d=` of the signature must be aligned with the From domain (a record of an unrelated domain that fails to resolve changes nothing, so it is no way to evade a policy). **No usable From** (none, empty, a group, or a mailbox that does not parse) is treated as a failure under a reject policy: `554 5.6.0` when every accepted recipient's domain says `reject`, otherwise the copies of the `flag` and `reject` domains are flagged. SPF or DKIM failing alone never rejects. Each domain chooses a DMARC action (`record_only`, `flag`, `reject`): `reject` refuses a `p=reject` failure with `550 5.7.1` **only if every accepted recipient's domain says reject** (otherwise the copies of the `reject` domains are stored flagged and nothing is lost for the others); a temporary error (DNS failure, timeout, or a failure that depends on a mechanism that failed temporarily) under `reject` is `451 4.7.0` and never an acceptance unverified. `flag` marks a quarantine or reject-policy failure with `X-EggMail-Dmarc: flagged` and `disposition = flagged`; nothing is moved or dropped.
- **Bounces.** A report to a bounce or SRS address from the null sender is accepted up to the normal size limit (some servers return the whole original) and only its first 256 KiB are read; a message to a bounce address from any other sender is limited to 1 MiB. A recipient at a `bounce.<name>` host costs a storage lookup only when it carries a valid signed token (10 uncached lookups a second per client, 200 for the process; over it `451`): without a token the host is answered from the cache, so the first bad-token probe to a verified return-path host that no real bounce has used yet gets `550 5.7.1` instead of `550 5.1.1`.
- **What changes for every listener, not only with `Inbound:Enabled`.** The per-address connection cap counts an IPv6 client by its /64 on all listeners; the trace header written for every received message shows a HELO name outside ASCII with `_` for those characters; the limits on `bounce.<name>` lookups apply to the bounce listener as well, and a bounce report is read from its first 256 KiB. Everything else about the bounce listener is as before when `Inbound:Enabled` is off.
- **Headers.** `Received` then `Authentication-Results` (authserv-id `Inbound:AuthenticationResultsId`) are prepended. A message whose first line starts with white space is refused (`554 5.6.0`): it would continue our header; fields whose name reads as ours once control characters are dropped (`X-EggMail-Dmarc<VT>:`), and lines without a colon that look like them, are removed. Removed first: every `Authentication-Results` that claims our authserv-id (or the host name) or cannot be parsed, and every `X-EggMail-*` field except a forward hop marker whose signature verifies for the body (only the highest valid one is kept). A message whose header block is larger than the parser records (over 1000 fields or 256 KiB) is refused, so nothing hides behind the limit.
- **DNSBL privacy.** With `Inbound:Dnsbl:Zones` set, the connecting address of each connection that has an inbound recipient is sent to the list operator. Decide that on purpose.
- **Metrics** `mta_inbound_*` (see [Monitoring](#monitoring)): recipients and messages by outcome, verification results by mechanism, verification time and slots, blocklist lookups, limiter size and evictions (a growing `remote` eviction count is a flood from many addresses), transactions refused as a whole, and `mta_inbound_config_age_seconds` (alert when it keeps growing: the refresh of domains and routes has stopped and mail will soon be deferred with `451`). Logs name neither senders nor recipients.

**Abuse handling.** Port 25 is open to everybody, so some of what arrives is abuse. What to watch, and what to do, in the order that costs the least:

| You see | It usually is | Do |
|---|---|---|
| `mta_inbound_recipients_total{outcome="unknown_mailbox"}` climbing, sessions ending with `421` after ten errors | Harvesting: a sender guesses local parts | Nothing needs stopping: ten errors end a session and the per-address connection cap bounds the retries. A tenant that does not want the signal publishes a catch-all route. Block the address at the firewall only if it is a nuisance |
| `outcome="rate_limited"` for one domain; `mta_inbound_limiter_evictions_total{limiter="remote"}` growing | A flood to one domain, or from very many addresses | Lower the domain's `maxMessagesPerMinute` (API or dashboard; a tenant may lower it, only the operator raises the ceiling `Inbound:MaxMessagesPerMinute`); turn on a blocklist as `Flag` first, then `Reject` once you have seen what it would have refused |
| `outcome="mailbox_full"`, `GET /inbound/usage` near the limits | A domain or tenant filling the disk | The limits do their job (`452`, senders retry). Raise a limit on purpose, shorten `retentionDays`, or erase mail with `DELETE /inbound/messages?...` (a sender, a recipient, a time range) |
| `mta_inbound_messages_total{outcome="rejected_dmarc"}` or many `flagged` messages | Spoofed mail for a domain that publishes `p=reject` | Set the domain's DMARC action to `flag` (stored and marked) or `reject` (refused with `550 5.7.1`). Recommended for any domain that receives mail from people: `reject`, after a week of `flag` |
| `mta_inbound_verification_slots_in_use` at its maximum, `451 4.7.0 Server busy` | A flood of messages that all need DNS, or a DNS server that answers slowly | The slots are the bound (and a share per /24 and /64). Check the resolver first (`Dns:Servers`); raise `Inbound:Verification:MaxConcurrency` only if the resolver can take it |
| `mta_inbound_config_age_seconds` growing | The refresh of domains and routes has stopped (storage down); after 5 minutes every recipient gets `451` | Fix the storage; no mail is lost, senders retry |
| One tenant's forwards produce `message.bounced` events, complaints or a falling reputation of its domain | **Forwarded spam**: the tenant relays what it receives to a provider that objects | Delete the route (a pending action of a deleted route fails with `route_deleted`; disabling a route only stops it matching new mail, what is pending still runs), add the targets to the suppression list, lower the tenant's sending caps, or suspend the tenant (`450` for its domains, its forwards stop). A forward is the tenant's own outbound mail, subject to its caps and warm-up, and carries the tenant's domain in the envelope |
| Mail from a sender you want gone | Abuse by one sender | `DELETE /inbound/messages?sender=...` removes what is stored; to refuse it at the door lower the limits or use the blocklist; there is no per-sender block list in the server |

* **Evidence.** The raw message of an abusive mail (`GET /inbound/messages/{id}/raw`) carries the `Received` header with the client address and TLS version and our `Authentication-Results`; the stored row has the HELO name, the envelope and the verdicts. Download it before you erase.
* **The abuse mailbox.** `postmaster` and `abuse` at the **shared bounce domain** are accepted without a token and dropped (they exist so that mail systems that insist on them can be told yes). Publish an abuse contact that a person reads on another domain, and register that domain as a receiving domain with a route for `abuse` and `postmaster` (a `postmaster` with no route is stored with the `store` action and shown in the dashboard).
* **Privacy.** Received mail is other people's mail: the default retention is 7 days, `0` (forever) shows a warning and can be forbidden with `Inbound:MaxRetentionDays`. For an erasure request use the erase call with a filter; deleting a domain with stored mail needs `purgeInbound=true`. A DNS blocklist tells the list's operator which addresses connect to you.
* **What does not exist.** No content filter, no greylisting, no per-sender block list, no automatic reply of any kind. Do not rely on EggMail alone to keep a mailbox clean.

**Storage.** Received mail, the settings and routes of the domains that receive it, and the state of the route actions are stored like the rest of the data ([design.md section 11](design.md#11-inbound-mail), decision 95). What an operator should know about the storage and the API (the SMTP receive path, the route actions and the dashboard pages are separate changes; until the receive path ships no mail arrives and the tables stay empty):

- **Where it lives.** Settings and routes in the config part (`config.db`), messages and their bodies in the queue part (`queue.db`): `inbound_domain_settings`, `inbound_route`, `inbound_message`, `inbound_message_raw` (a body is a separate row so lists and claims never read it). One row and one body per accepted recipient. On PostgreSQL they are ordinary tables in the one database. Stored mail grows the hot `queue.db`: a deployment that stores a lot of mail should use a finite `Inbound:RetentionDays` (or per-domain `retentionDays`) and the per-domain `maxStoredBytes`, or PostgreSQL.
- **Retention.** A message (row and body) is deleted when it is older than its domain's `retentionDays`, else `Inbound:RetentionDays` (default 7); **`0` keeps forever**, which shows as the health warning `retention_unlimited:Inbound:RetentionDays` and as `retention_unlimited` in the settings API. The job is `inbound_retention` of the storage maintenance (every five minutes with the other jobs, safe on several replicas): batched deletes on both backends (at most 100 messages and 64 MiB of bodies per write, fewer when `Sqlite:RetentionDeleteBatchSize` or `Storage:Postgres:RetentionDeleteBatchSize` is lower, with the configured pause between batches; the message row goes first, then its body). The cutoff is read from the current settings when the job runs, so shortening a domain's retention frees old mail at the next run. **A message whose action is still pending is never deleted by retention.** A forward that completed has no body; a discarded message never had one.
- **The operator's limits** are ceilings, and the API shows what applies as `effective` values: `Inbound:MaxMessageSize` (default `Smtp:MaxMessageSize`; a domain can lower it, never raise it), `Inbound:MaxMessagesPerMinute`, `Inbound:MaxMessagesPerMinutePerRemote`, `Inbound:MaxStoredBytesPerDomain`. The receive path applies the same ones; a domain's own settings override them.
- **API.** Scopes `inbound:read` (list, search, show, download, usage) and `inbound:write` (change settings and routes, delete, retry, erase) ([api.md](api.md#inbound-mail-inboundread-and-inboundwrite-scopes)); a key may hold both, and neither implies the other. Create the keys with `POST /api-keys` (`"scopes": ["inbound:read"]`) for the application that reads received mail. Raw messages and attachments are only ever served as downloads (`Content-Disposition: attachment`, `nosniff`, no caching). **A tenant can only lower the limits above, never raise them**; the API refuses a larger value. `DELETE /inbound/messages?sender=...` erases everything of a tenant that matches (a data-subject request); it needs at least one filter.
- **Deleting a webhook endpoint** that an inbound route uses is refused with `409` (`webhook_endpoint_in_use`, enforced by the storage write itself, and a route cannot name an endpoint that does not exist for its tenant); deleting a domain deletes its inbound settings and routes, and is refused with `409` while the domain still has received mail unless `purgeInbound=true` is given.
- **`inbound:write` decides where future mail goes.** A route sends every matching message to the endpoint or addresses the key names, so a leaked key with `inbound:write` reads the mailbox from then on without ever calling `inbound:read`; treat the two scopes as equally sensitive. A `forward` route needs the `send` scope as well. Deleting a domain that still has received mail needs `?purgeInbound=true` (and `inbound:write`), which deletes the mail first.
- **Large deletes are batched.** An erasure (`DELETE /inbound/messages?...`), the retention job and `purgeInbound` delete at most 100 messages and 64 MiB of bodies per write, with a short pause between, so they do not stall intake or deliveries on SQLite (one writer) or hold long transactions on PostgreSQL. A ceiling that the operator lowers later is applied at run time (`min(domain value, ceiling)`), and a request that only turns a domain off is never refused because of it.
- **Backups and the backend switch.** A SQLite backup or `pg_dump` has all of it. The switch bundle (format 1.3) carries the four tables: settings and routes with the config part, messages and bodies with the queue part (the body in a body pack, like the spool). Pending actions are held on the source until the switch finishes, so none runs twice. `--skip-history` does not skip received mail (it is not history), so a deployment that keeps a lot of it makes the bundle, the export and the verification that large. A bundle of format 1.2 (without inbound tables) imports into a build that has them and starts with no inbound data; a bundle with the tables is refused by a build that does not know them (the import stops at the first unknown table before anything is applied), so upgrade the target before switching to it.
- **Route actions (webhook, forward, store, discard).** A pool of `Inbound:Action:Concurrency` workers per replica claims the pending actions (several replicas on PostgreSQL split them with `FOR UPDATE SKIP LOCKED` inside the per-tenant pick described below; SQLite has one process), counts the attempt at the claim, and records the result. A failed attempt moves to the next rung of `Inbound:Action:RetrySchedule` (eight attempts over about 27 hours) and then the action is `failed` with a short code in `actionLastError` (`webhook_http_503`, `webhook_timeout`, `webhook_ssrf_blocked`, `endpoint_disabled`, `route_deleted`, `too_large_for_raw_webhook`, ...; never a URL, an address or the receiver's answer) and the tenant's endpoints that subscribe to `inbound.action.failed` (or `*`) are told. **Anything that stops an attempt for a reason that is not the message's counts as an attempt too** (a disabled endpoint, a suspended tenant, `Inbound:Enabled` off): nothing stays pending for longer than the ladder, and `retry` (API or dashboard) starts a new ladder after the cause is fixed. A runner that dies in the middle of an attempt has used the attempt up, so a message that kills its runner every time ends `failed` (`attempts_exhausted`) instead of being claimed for ever. The action that runs is the route's **current** one: a route that became `store` or `discard` while mail waited completes it as `done` with the note `route_is_now_store` / `route_is_now_discard` (nothing is delivered, nothing is deleted); a deleted route fails it with `route_deleted`. Webhook calls use the same HTTP stack as every other webhook (Standard Webhooks signature, the SSRF guard with the tenants' allowlists, no redirects, no proxy, `Webhooks:Timeout`), and the endpoint's failing streak, the `410` switch-off and the `Webhooks:DisableAfter` rule apply to inbound calls too. `webhook-id` is `evt_<inbound id>` and stays the same across automatic retries; a manual `retry` makes it `evt_<inbound id>-<n>`. **One tenant cannot take the whole pool or starve the others** (`Inbound:Action:MaxConcurrencyPerTenant`): the claim itself takes a tenant's oldest due rows up to the limit less what the tenant already has in flight on the replica (nothing at the limit), so another tenant's actions are claimed even behind a backlog of a dead receiver, and no claimed action waits for a slot. The pick costs one index probe per tenant that has pending actions, not a read of the backlog: with one tenant holding 300 000 due rows a claim takes about 1 ms on PostgreSQL and about 0.6 ms on SQLite (a window over all due rows took 75 ms and 200 ms). On PostgreSQL the rows a claim picks are locked with `SKIP LOCKED`, so replicas that claim at once take different rows and none comes back empty while work is left. Replicas apply the limit independently, so the cluster-wide share of a tenant is at most the limit times the number of replicas. A route that became `discard` while mail waited completes `done` with `route_is_now_discard` and **keeps the stored message until retention** (nothing is deleted by a route change; the tenant can still read or delete it).
- **Upgrade note.** Schema version 8 (SQLite files are upgraded at the first start; PostgreSQL `V008`) adds the four tables and an index on `inbound_message`; no existing table changes and nothing is rewritten, so the upgrade is quick on any size of database. Schema version 9 (SQLite `queue.db` at the first start; PostgreSQL `V009`) adds one partial index on `inbound_message (tenant_id, action_next_attempt_at, id) WHERE action_state = 0` for the per-tenant claim; schema version 10 (`V010`) one partial index on `delivery_queue (tenant_id, sending_domain) WHERE source = 4` (the rows of forwards only), which the forward action counts through before it queues a copy. Building it blocks writes to `inbound_message` while it runs, which takes seconds for a million pending rows and nothing when inbound mail was never used.

## Mailboxes

A mailbox (decision 124) is an address people read and write mail with. Tenants create mailboxes in the dashboard or through the [API](api.md#mailboxes-mailboxes-scope-addition); each belongs to a domain of the tenant.

- **Receiving needs `Inbound:Enabled=true`** and the MX record of the domain, like the routes above. The domain needs no inbound settings and no route of its own: having a mailbox is enough. The address of a mailbox or alias comes before the routes of the domain, and `anna+anything@` reaches `anna@`. The mail is kept in the mailbox only; it does not appear among the received messages of the domain, and no webhook of the tenant is called.
- **What a sender can see.** `450 4.2.1` for a suspended mailbox, `452 4.2.2` for a full one (looked at when the recipient is named, so one last message may take it over its size), `452 4.5.3` when one transaction names a mailbox and a recipient of a route (senders repeat the rest), `550 5.7.1` or `451 4.7.1` when the spam filter refuses the message.
- **Spam.** A message goes to the Spam folder when it fails DMARC under a policy of `quarantine` or `reject` or has no usable From address, when the spam filter says so, or when the server that sent it is on a list of `Inbound:Dnsbl:Zones` with the action `Flag`. A domain whose DMARC action is `reject` refuses the first kind instead. Spam and Trash are emptied after `Mail:DiscardedDays`.
- **Spam filter.** EggMail has no filter of its own; it asks rspamd (`SpamFilter:Rspamd:Url`) while the sender waits. `add header`, `rewrite subject` and `quarantine` put the message into Spam, `reject` refuses it, `soft reject` asks the sender to come back, and everything else, `greylist` included, delivers it. When rspamd does not answer the message is delivered, so watch `mta_spam_checks_total{result="unavailable"}`. rspamd sees the whole message: keep it on a private network.
- **Sending.** A mailbox writes only as its own address or one of its aliases, to at most `dailySendLimit` recipients a day (UTC), and a copy stays in its Sent folder. The copy shows what happened to each recipient; when a message could not be delivered, a notice appears in the inbox, in the same conversation. The message history of the tenant lists such messages without their subject or content.
- **Size.** A mailbox holds up to its own quota (`Mail:DefaultQuotaBytes` unless it sets one). A tenant can have a quota for all its mailboxes together, which an administrator or a platform sets; when it is reached, each of its mailboxes is full, whatever its own quota. Mail that arrives in several mailboxes in the same moment may take a tenant slightly over it. A full mailbox receives, sends, copies and imports nothing until something is deleted for good: mail in Trash still counts, and so does a deleted mailbox until its 30 days are over. Received mail of routes and the history of sent messages do not count towards a quota; they are in the [usage figures](api.md#storage-in-use-addition).
- **Live updates.** The webmail and apps hold a connection to `/api/v1/mail/events` open. A reverse proxy in front must not buffer it (nginx honours the `X-Accel-Buffering: no` the server sends) and must allow more than 20 seconds without data, the time between two signs of life. Each server process looks for new mail in the followed mailboxes every 2 seconds with one query, whatever their number, so replicas need no connection to each other.
- **Bounces that arrive later** (another server took the message and returned it afterwards) are matched to the message through the history: with `History:Mode=StatsOnly` they reach the tenant's webhooks but not the mailbox.

### Mail apps (IMAP and SMTP)

Outlook, Apple Mail, Thunderbird and phone apps read a mailbox over IMAP and send through the submission listeners.

- **Signing in.** User name: the address of the mailbox or an alias. Password: an app password, which the person makes in the webmail or a platform makes for them ([api.md](api.md#mail-apps)). The dashboard password does not work, so losing a phone costs one app password. Deleting it, disabling the person, suspending the tenant or ending the membership disconnects the app within 30 seconds. A password reset leaves app passwords alone: delete them too when an account was taken over.
- **What to publish.** Container port 4993 as 993 and 4465 as 465. Set `MailClients:Hostname` when apps connect by another name than `Hostname`, and `MailClients:ImapPort` or `MailClients:SubmissionPort` when you publish other ports. The certificate must cover that name: mail apps refuse a self-signed one.
- **Setup without typing.** The two SRV records of the domain help the apps that read them. Thunderbird asks `https://autoconfig.<domain>/mail/config-v1.1.xml`: point `autoconfig.<domain>` at the dashboard port and add the name to the certificate. An iPhone, iPad or Mac takes the profile from the webmail. Everything else gets the names and ports from the webmail's settings.
- **One account is one mailbox.** Somebody with two mailboxes adds two accounts and may use the same app password for both. Folders, flags and keywords are the ones the webmail shows; moving mail into or out of Spam teaches the spam filter from an app too. A member with the `read` permission, or anybody while the mailbox is suspended, opens the folders read-only.
- **Sending.** The sender must be an address of the mailbox, in the envelope and in `From` (`550 5.7.1` otherwise), and the daily limit of the mailbox applies (`450 4.7.1`). The server keeps the copy in Sent; when the app stores its own copy of the same message, it is not kept twice.
- **Guessing.** Ten wrong app passwords for one user name from one address lock that pair for 15 minutes, for IMAP and SMTP together. Other people behind the same address, and the same mailbox from elsewhere, are not affected.
- **During a storage switch** apps can read, and every change is refused until it ends.
- **Searching** the text of messages finds words by their beginning, not any part of a word.

### Importing old mail

People copy the mail of an account they had before into their mailbox from the webmail, or a platform's own app does it through the API ([api.md](api.md#importing-mail)). There are three sources: any mail server that speaks IMAP (Gmail and most others want an app password for it), a Microsoft account, and files (mbox, as Google Takeout and Thunderbird write it, and eml).

- **What is copied.** Every folder with its messages, dates and marks (read, starred, answered, forwarded). Inbox, Sent, Drafts and Archive go into the folders of that kind, other folders keep their names. Spam, Trash and messages marked as deleted stay behind. Gmail's "All Mail" is copied last and gives only what no other folder had, into Archive. Nothing changes in the old account, and copied mail causes no notifications and no webhooks.
- **Nothing is copied twice.** A message the mailbox has already is skipped, so an import can be run again to fetch what arrived since then.
- **Interruptions.** Progress is saved after every few megabytes. When the server stops or the old account breaks off, the import goes on from there; it tries 40 times over about a day and a half, first after 15 seconds and later every hour, because some providers limit how much can be read in a day. A full mailbox pauses the import. A paused import is closed after 7 days, and one of files 24 hours after its last part.
- **Passwords.** The connection is always encrypted and the certificate checked. The password (or, for Microsoft, the refresh token) is stored encrypted with the key ring and deleted when the import ends. Wrong passwords count per person and lock like sign-ins do.
- **Network.** The server connects to an address somebody typed, so it reaches public addresses only. Set `Import:AllowedNetworks` to copy from a mail server in your own network.
- **Microsoft.** Register an app in Microsoft Entra with the redirect address `<Dashboard:PublicUrl>/api/v1/mail/imports/microsoft/callback`, the delegated permission `IMAP.AccessAsUser.All` of Office 365 Exchange Online and `offline_access`, and a client secret. Then set `Import:Microsoft:ClientId` and the secret.
- **Files.** They arrive in parts of a little more than `Smtp:MaxMessageSize` and are not kept, so a large export needs no space here besides its messages. A reverse proxy in front must allow bodies of that size.

### AI access

People can let an AI read, sort, draft or send mail for them ([ai-agents.md](ai-agents.md)). The AI connects to `/mcp` on the dashboard port, either by signing in (needs `Dashboard:PublicUrl` with https) or with an agent key the person makes in the webmail.

- **What it may do** is decided by the person for each connection and checked by the server at every call: which mailboxes, drafts, sorting, sending (never, after approval, directly), to whom and how many messages a day. A new connection only reads.
- **What it can never do**, whatever was allowed: delete for good, change settings or members, make app passwords, or use anything else of the API.
- **Mail is written by strangers.** A message can carry text that tries to give the AI orders. The limits above hold all the same, and text that HTML hides from people is left out of what the AI reads. Advise people to allow sending only after approval, and to give an AI an address of its own instead of their main mailbox.
- **Following it.** Every call is in the activity list of the person (with subjects and recipients, without the text of messages, for `Mail:ActivityDays`) and in `mta_agents_tool_calls_total`. `mta_agents_tokens_total{outcome="reused"}` above zero means a refresh token was copied.
- **Turning it off.** `Mcp:Enabled=false` stops every connection; the connections are kept for when it is turned on again.
- **Proxy.** `wait_for_message` holds a call for up to 50 seconds: allow at least 60 seconds without data on `/mcp`. Forward `/oauth/` and `/.well-known/oauth-` as well.
- **The server reads one page from outside**: the client metadata document of an application that names itself by an address. It reaches public addresses only.

## Gateway for servers without a public address

A server at home, on a laptop or behind a company firewall has no open port 25, and other mail servers would not take its mail. It can use this server as its gateway (decision 133). The gateway receives the mail for its address and keeps it encrypted until the server fetches it, and sends what the server writes. The server at home needs outgoing connections only: https, and TLS to the submission port.

### Running a gateway

1. Set `Gateway:Enabled=true`. The server needs `Inbound:Enabled`, `Dashboard:PublicUrl` with https, and the submission port with TLS from the first byte published (465, see `MailClients:SubmissionPort`).
2. Decide which addresses linked servers get. A `tenant` user can always use a verified domain of the tenant. For everybody else, set `Gateway:SharedDomain` to a domain registered and verified here, with its MX record on this server.
3. A reverse proxy in front must allow at least 60 seconds without data on `/api/v1/gateway/mail`, and bodies as large as `Smtp:MaxMessageSize`.

- **What a shared address may do.** It writes only to people who wrote to it first, and whose own server proved it with SPF, DKIM or DMARC. So nobody uses the shared domain to send advertising. An address that was given up stays reserved for the person who had it, and names such as `support` or `postmaster` are never given out.
- **What the operator sees.** Waiting messages are in the list of received messages of the tenant that owns the domain, with sender and recipient but without subject or content. The content is encrypted with the key ring of this server, so whoever has the key ring can read it.
- **Limits.** `Gateway:DailySendLimit` for sending, `Gateway:MaxHeldMegabytes` and `Gateway:MaxOfflineDays` for what waits. A server that stays away longer than `Gateway:MaxOfflineDays` gets no new mail until it is back; what it has already is kept for `Gateway:MaxHeldDays`.
- **Ending a link.** The person removes the server in the webmail, an administrator with `DELETE /api/v1/admin/linked-servers/{serverId}`. It stops at once. Disabling the person or suspending the tenant pauses the servers they linked: senders get `450` and try again.
- **Watching it.** `mta_gateway_held_total` against `mta_gateway_handed_over_total{outcome="stored"}`; `mta_gateway_given_up_total` counts what was never fetched.

### Connecting a server to a gateway

```
mta connect https://mail.example.com --name Laptop --agent-key-file agent.key --Sqlite:DataDirectory=/data
```

The command prints an address and a code. Open the address, sign in at the gateway, compare the code and choose the address of the server. The command then creates the mailbox and an account for it, prints its password once, and goes on running as the server. After that, start the server as usual (`mta serve`): the connection is kept in its database. `--agent-key-file` also makes a key for an AI on this computer ([ai-agents.md](ai-agents.md)), which may send 20 messages a day. With several tenants name one with `--tenant SLUG`.

- **The server must be stopped** for `connect` and `disconnect` (exit code 3 otherwise). The other exit codes: 1 the gateway cannot be reached or is none, 4 the request was turned down or nobody answered it within 10 minutes, 64 the command was not understood.
- **With a domain of your own** every mailbox you create in that domain is announced to the gateway, usually within half a minute. On a shared domain the server has the one address it was given.
- **No DNS records are needed** for the domain of the gateway on this server, and `mta domains records` says so. All mail of that domain leaves through the gateway, never directly.
- **When the connection breaks** the server tries again after a second, then less often, up to once a minute. Mail waits at the gateway meanwhile and is stored once, however often it is handed over.
- **`mta disconnect https://mail.example.com`** ends the link on both sides. The mail you have stays. A domain of your own then needs its records like any other ([Adding a sending domain](#adding-a-sending-domain-and-its-dns-records)).

## Cancelling queued mail

A message that has not been delivered yet can be stopped from the message page of the dashboard (**Cancel delivery**) or with `POST /api/v1/messages/{id}/cancel` ([api.md](api.md)); the caller needs the `send` scope. What an operator should know:

- It works on recipients that are *waiting*: queued, or deferred until their next retry. A recipient whose delivery attempt is running at that moment (it holds a lease) is left alone and reported as `inFlight`; try again after the attempt, which lasts seconds. A recipient held by a backend switch is reported as `transferHeld` until the switch is finished or rolled back. A stuck lease (a worker that died) runs out after `Delivery:ClaimLease` (15 minutes by default), and the recipient is cancellable from then on; because the outcome of that attempt is unknown, the cancel is recorded with a `possible_duplicate` event.
- A cancelled recipient is final: `cancelled` event, no retry, no bounce message to the sender, no suppression and no statistics counter (the "recent events" list shows it). The accepted count of the statistics stays, so accepted minus the other counters includes cancelled mail. A `message.cancelled` webhook event is published to the tenant's subscribed endpoints.
- It does not need per-message history: with `History:Mode=StatsOnly` it still works (no events or status are recorded, and the answer carries no status).
- There is no audit log of who cancelled: the `cancelled` events in the message history are the record. Cancelling during a backend switch is refused with `503` like every queue write.
- **Upgrade note:** schema version 7 adds an index on `delivery_queue (message_id)` so that cancelling does not scan the queue. SQLite builds it at the first start (the queue file is locked meanwhile); on PostgreSQL the migration's `CREATE INDEX` blocks writes to `delivery_queue` while it builds. Both are quick for a queue of some hundred thousand rows; on a much larger queue run the migration (`mta migrate-db`) in a quiet moment. The build time on very large queues was not measured.

## Bounces caused by the receiving server's capabilities

EggMail sends 8-bit bodies with `BODY=8BITMIME` and internationalized mail with `SMTPUTF8` when the receiving server offers them, and converts or refuses when it does not. Three permanent failures name this in the bounce text (none of them suppresses the recipient): `5.6.1` the server has no 8BITMIME and the message could not be converted to 7-bit (the text says why, for example 8-bit header fields in an attached message); `5.6.9` the message has UTF-8 header fields and the server has no SMTPUTF8 (a change from earlier versions, which sent such mail as is; headers are not downgraded, RFC 6857); `5.6.7` the sender or recipient address has non-ASCII characters before the `@` and the server has no SMTPUTF8 (when only some recipients are affected the others are delivered, and the affected ones are offered to the domain's other mail hosts first). A configured `Delivery:BounceDomain` makes the envelope sender an ASCII bounce address, which avoids `5.6.7` for the sender. Bounce reports about internationalized recipients are RFC 6533 reports (`message/global-delivery-status`).

## Protecting the key ring (`Secrets:KeyProtection`)

DKIM keys, webhook secrets, TLS private keys and the ACME account key are encrypted with ASP.NET Core Data Protection; the key ring itself lives in the database. `Certificate` encrypts the ring with a PFX held outside the database. `Kms` wraps every ring element with a key that is kept outside the database: with `Secrets:KmsProvider=LocalKey` that is a random 32-byte key from a mounted file or an environment value.

```sh
umask 077 && openssl rand -base64 32 > /run/secrets/eggmail-keyring.key     # readable by the EggMail user only
# Secrets__KeyProtection=Kms  Secrets__KmsKeyFile=/run/secrets/eggmail-keyring.key
```

`Secrets:KmsKey` (the key in an environment value) works but is visible in the process environment; the start logs a warning, as it does for a key file that other users can read. Elements are sealed with AES-256-GCM and record the provider and a key id, so starting with another key stops with a message naming both. A missing or unusable key is a configuration error at start (exit 2).

**The stored ring must fit the configuration.** At start the ring is inspected before Data Protection touches it (otherwise a key it cannot read would be treated as missing and a new one created, stranding everything protected by the old ring). The start is refused, with a message, when the key is not the one the ring was wrapped with, when the ring holds keys encrypted with a certificate but `Secrets:KeyProtection` is not `Certificate`, or keys wrapped by `Kms` while it is not `Kms`. A ring that still holds keys written in the clear (from before protection was switched on) starts with a warning, and the backend switch does not count the instance as protected. **Changing `Secrets:KeyProtection`, or the key, on a ring that already holds keys is only supported with `mta secrets rewrap`**: with the server stopped and after a backup, `mta secrets rewrap` shows what it would change, `mta secrets rewrap --apply` protects keys stored in the clear and, with `--from-kms-key-file OLD`, moves keys wrapped by the previous key to the configured one. Keys encrypted with a certificate are not converted.

**A DKIM key that cannot be read holds the domain's mail** (decision 116). When the ring cannot decrypt a domain's active DKIM key (a wrong certificate or KMS key after a restore, a damaged row), the log says `DKIM key for <domain> cannot be read` at `Error`, `mta_delivery_dkim_key_failures_total` grows, and the domain's mail waits in the queue and is tried again every 5 minutes; it is never sent unsigned. Fix the ring (start with the certificate or key the ring was protected with) and the mail goes out within a few minutes. If the key is lost for good, rotate it (`POST /api/v1/domains/{id}/dkim/rotate`) and publish the new record: signing switches at the next check that finds it. Mail that waits longer than `Queue:MaxLifetime` expires with an ordinary bounce.

**Keep the key: without it the ring, and with it every secret in the database, cannot be opened.** There is no other key rotation. A cloud key service (AWS KMS, Azure Key Vault, Google Cloud KMS) is not included: it is an `IKeyWrapProvider` registered with `KeyWrapProviders.Register` in a custom build of the host and selected by `Secrets:KmsProvider`; see [open-questions.md](open-questions.md). Backend switching works with any of the modes (the source's key must be reachable during the export).

## Unicode support

Internationalized domain names and Unicode normalization depend on ICU. In invariant globalization mode (`DOTNET_SYSTEM_GLOBALIZATION_INVARIANT=1`, `InvariantGlobalization=true`, or a host without `libicu`) .NET gives wrong answers for anything outside ASCII without any error: an upper case or decomposed IDN becomes the wrong A-label, so a sender domain no longer matches the one that was registered. Before `mta serve`, `migrate-db`, `migrate-storage`, `admin` and `secrets` do anything they therefore run a self-test (A-labels of a precomposed, an upper case, a decomposed and a CJK name, U-label round trip, NFC normalization) and, if it fails, print what was wrong and how to fix it and exit with code 71 before opening any storage (`--version`, `--healthcheck` and `self-test` itself are exempt). The probes go through the same code the mail pipeline uses for domain names (`DnsName`, the address parser). `mta self-test` runs the same test and prints the result (exit 0 or 71): use it to check an image or a host. The published image is the chiseled `-extra` variant with ICU. `Startup:RequireUnicodeSupport=false` starts anyway with a warning in the log (not recommended).

## Upgrades

**Attachment storage on SMTP.** SMTP submissions now follow the tenant's `Content:StoreAttachments` setting, and the operator default when the tenant never chose (they used to ignore both), so where `Content:AllowAttachmentStorage` is on and the default or a tenant says yes, SMTP mail with attachments is kept after delivery and uses disk for `Content:RetentionDays`. Check the tenants' settings and `Content:StoreAttachments` before upgrading if that is not wanted.

**VERP keys protected (schema version 11).** The first start moves the VERP keys from the plain setting `bounce.verp.keys` into the protected table `verp_key` (PostgreSQL `V011`, a new empty table, quick) with their ids, so the bounce and SRS addresses already sent keep verifying, and overwrites the setting. Backups taken before the upgrade still hold the plain key: keep them as protected as the database itself, or delete them once the new backups cover your restore window. The overwritten setting can also stay readable on disk for a while (SQLite free pages and the WAL until they are reused or `VACUUM` runs, PostgreSQL dead tuples until vacuum), so treat the old key as exposed to anyone with a copy of the database files: the automatic rotation (`Secrets:VerpKeyRotationDays`, decision 110) replaces it within the period, and the key is deleted once its addresses have expired; to replace it now, rotate at once (see "After a leak of the VERP key", decision 111). Restoring such a backup and starting this version moves its key again. Start this version once before running `mta migrate-storage` or a backend switch: the move happens at the first start, so a bundle exported before it still carries the plain setting.

**Sending domain in the history (schema version 12).** `message_index` gains `sending_domain_id` (SQLite: a column added to history.db; PostgreSQL `V012`, a nullable column on the partitioned parent, no rewrite). From then on a bounce or complaint is confirmed only against a message of the sending domain its bounce address was issued for (decision 118). Messages stored before the upgrade have no value and are confirmed as before, so nothing is lost for mail in flight; that ends by itself about 19 days later. Mail accepted by an older replica during a rolling PostgreSQL upgrade is treated the same way.

Take a backup, pull the new image, restart. Schema changes run at start (SQLite: automatic; PostgreSQL: `Mail:Database:Migrate`, owner role). Schema version 4 builds an index on the history index (`message_index`) of every partition on PostgreSQL, which blocks intake writes for the duration; on a large history run `mta migrate-db` in a quiet moment before the rollout. Schema version 7 does the same for the index on `delivery_queue (message_id)` (see Cancelling queued mail above). Roll back by restoring the backup and starting the old image. Backend switching (SQLite ⇄ PostgreSQL) is a separate, manual procedure (`docs/design.md` section 4.6; engine, CLI, admin API and dashboard wizard are built, see [components/switch.md](components/switch.md)).

## State kept across restarts

Four things the server counts or learns while running are written to the database in the background, so a restart (and, on PostgreSQL, another replica) sees them: the last DNS check result of every record of a domain, the hourly and daily sending counters behind the sending caps (`Sending:GlobalPerHour` and the others) and the warm-up, the TLS-RPT counters, and the reports that could not be delivered yet. They are flushed every 10 seconds (counters) and every minute (TLS-RPT) and when the process stops, so a graceful restart loses nothing and a crash loses at most that last interval (the caps may then be overshot by what was sent in those seconds). With several replicas on one PostgreSQL database the caps are shared with a lag of one flush interval and each daily TLS report is sent once ([Running more than one replica](#running-more-than-one-replica)). Global settings changed in the dashboard (`/admin/settings`) are stored at once and applied at the next start.

## Running more than one replica

Only with the PostgreSQL backend (SQLite is one process on one volume, by design). Point every replica at the same database with the same `Secrets` configuration; each replica generates a unique name for itself at start. Nothing needs to be configured for the replicas to find each other: they beat in the database every 5 seconds.

What is shared between replicas, and what is not (decision 82):

| What | With N replicas |
|---|---|
| Queue, history, suppressions, configuration, certificates and ACME renewal, domain verification, `Domains:Bootstrap` | One copy in the database; claims use `SKIP LOCKED`, renewals, checks and the start-up registration of domains take leases (a replica that finds the `domains-bootstrap` lease taken skips it; each domain is registered and its records are logged once) |
| Failed-login lockout (`SMTP AUTH` and the API/dashboard sign-in) | One budget for all replicas (10 failures per address and per user name in 15 minutes), counted in the database as keyed digests. Costs one small read per login attempt, one write per failed attempt, and a delete after a success that follows failures. If the database cannot be reached or is slow each replica counts on its own until it is back |
| Connections and messages per minute to one destination (`Delivery:Throttle:MaxConnections`, `Delivery:Throttle:MaxMessagesPerMinute`) | The ceiling holds for all replicas together: each takes its share (a ceiling of 20 connections is 7, 7 and 6 on three replicas). A replica that joins or leaves is noticed within about 5 s (a replica that dies within 20 s); until then the sum of the shares can be above a ceiling for a few seconds. Set `Delivery:Throttle:MaxConnections` at least as high as the number of replicas, otherwise every replica still gets one |
| A destination that throttled one replica, a mail server found down | The other replicas slow down or skip an MX host within about 5 s, for at most the base cool-down (5 minutes) and not if they connected to it in the last 2 minutes; relay routes are never opened by another replica. Each replica still probes a down server itself once its cool-down is over |
| Sending caps and warm-up (`Sending:GlobalPerHour` and the others) | Shared through the database with a lag of one flush interval (10 s): a cap can be overshot by what the other replicas send in those seconds. Set a hard ceiling lower by that amount |
| TLS reports | One report per domain and day, with every replica's counts |
| Counting the storage in use | One replica does it for all (lease `usage-count`); another takes over within 25 minutes when it stops |
| Inbound connection limits (`Smtp:MaxConnections`, `MaxConnectionsPerIp`, `MaxInFlightBytes`), the API request memory budget | Per replica (they protect that process); behind a load balancer the per-address limit is per replica |

Things to get right:

- **Clocks.** The replica set and what replicas tell each other about destinations are timed by the database's clock, so replica clocks do not enter. Leases (renewals, domain checks, the TLS report job) and the failed-login buckets use each replica's own clock: keep them within a minute of each other (NTP).
- **Rolling updates.** A new replica joins the set before it delivers; the old one leaves when it stops (SIGTERM; give it the 60 s grace). A replica killed without leaving is dropped by the others after 20 seconds, and in the meantime it holds a share that nobody uses.
- **Rolling updates across a schema version.** The first new replica migrates the schema at start (`Mail:Database:Migrate=Auto`; otherwise apply `mta migrate-db` first). Replicas of the old build that are already running keep working, because the migrations are additive; but an old build that restarts after the migration refuses to start (the schema is newer than it knows), so roll forward and do not restart old replicas in between; to go back, restore the backup and start the old image ([Upgrades](#upgrades)). Builds before schema version 6 take no part in the coordination: while they run, the new replicas share the destination ceilings and the failed-login budget among themselves only, so the old ones come on top of the ceilings, and failed logins at an old replica are not counted by the new ones.
- **A database that cannot be reached for a while.** A replica that cannot beat for 20 seconds is dropped by the others while it keeps its old share, so for that time the shares add up to more than a ceiling; it rejoins at its next successful beat. Its claims are failing too, so it sends little in that time. The coordination uses two database connections of its own (pool `eggmail-coordination`), so a busy queue does not delay the beat.
- **A delivery that was being sent when its replica died** is picked up by another replica when its lease (`Delivery:ClaimLease`, 15 minutes) runs out and is flagged `possible_duplicate`. Lower the lease only if remote conversations are short: a delivery that takes longer than the lease is sent by two replicas, both flagged.
- **Connections.** Keep the sum of the pool sizes of all replicas below about half of `max_connections` of the database (design section 4.2). The coordination adds a handful of tiny statements per replica every 5 seconds, on its own two connections, and one read per login attempt.

## Graceful shutdown

On SIGTERM the SMTP listeners stop accepting, running deliveries are given time to finish, the rest are returned to the queue unchanged (a delivery that may already have been sent is flagged `possible_duplicate`), then the process exits. Give the container at least 60 s of termination grace.

## Load, benchmark and soak tests

Before trusting a configuration with real mail, measure it on your hardware. `bench/run-local-matrix.sh` runs the throughput matrix (both backends, durable and non-durable, ingest and delivery) on the machine you are on and writes a table ([benchmarks.md](benchmarks.md#the-same-matrix-on-a-laptop-or-a-server-of-your-own)). `bench/soak/run-soak.sh` runs the real `mta serve` for hours under mixed load, kills it with `kill -9` on a schedule, restores backups into a second instance, and ends with a PASS/FAIL verdict on lost messages, unflagged duplicates, memory, descriptor and thread growth, error rate and queue drain ([soak.md](soak.md)). Both run on a laptop or a server without Docker (PostgreSQL from the binaries on `PATH`); the matching GitHub Actions workflows are `bench-throughput` and `soak`, dispatched by hand.
