# EggMail

An open-source, self-hosted **mail server** from [eggspot](https://github.com/eggspot), written in Rust. It sends your application's mail over SMTP or an HTTP API and tracks every delivery. It can also hold people's mail: mailboxes with a webmail, IMAP for other mail programs, an API for your own apps, and safe access for AI programs.

> **Status: not production-ready.** The newest version is a release candidate, `v0.1.0-rc.2`; there is no `latest` image until a stable release. The server has not exchanged mail with real servers on the internet yet. There are no publishable benchmark results and there was no independent security audit. [docs/progress.md](docs/progress.md) says exactly what is verified and what is not.

> **SQLite is fast by default, not power-loss-safe.** The SQLite storage runs with `PRAGMA synchronous=OFF` for its data files. A killed process or a restarted container loses nothing. If the **operating system crashes or the power fails**, the database **can be damaged**, and with it queued mail that was already acknowledged with `250`. EggMail says so in the log, in the dashboard and in a metric. Set `Sqlite:SyncMode=Full` (or `Normal`), or use PostgreSQL, when you need more. Details: [docs/design.md §4.4](docs/design.md#44-sqlite-backend).

> **Name:** the name EggMail is kept. No trademark search or registration is planned (owner decision); the MIT OR Apache-2.0 license covers the code, not the name ([docs/decisions.md](docs/decisions.md)).

## What it does

**Sends mail for your applications**

- Takes messages on ports 587, 465 and 2525 or through `POST /api/v1/messages`, queues them and delivers them to the recipients' servers, or through a relay you choose.
- Signs with DKIM, keeps to MTA-STS and DANE, retries, slows down when a provider asks for it, and warms up new domains.
- Records deliveries, bounces and complaints, tells your application with signed webhooks, and shows it all in a dashboard.

**Holds mail for people** ([mailboxes](docs/operations.md#mailboxes))

- Mailboxes on your domains, with aliases, shared addresses, quotas and a spam filter (rspamd).
- A webmail in English and Vietnamese at `/mail`, for desktop and phone.
- IMAP and SMTP with app passwords, so Outlook, Apple Mail and Thunderbird work.
- Import of old mail from another provider or from files.
- An HTTP API, so your own app can show a person's mail.

**Works with AI programs** ([docs/ai-agents.md](docs/ai-agents.md))

- An MCP server at `/mcp`, and `mta mcp` and `mta mail` for local programs. People decide what each program may do; sending waits for their approval unless they chose otherwise.
- A computer without a public address can have mail too: `mta connect https://mail.example.com` links it to an EggMail that receives and sends for it.

**Fits into a larger product**

- Admin keys and events for a system that manages customers, domains and mailboxes, sign-in with your OpenID Connect provider, message bodies in S3 or Cloudflare R2, usage per customer, domain and mailbox ([docs/integration.md](docs/integration.md)).

The protocols (SMTP, IMAP, MIME, DKIM, SPF, DMARC, ARC, DNS, MTA-STS, TLS-RPT, DANE) are our own code in packages with a short, checked list of dependencies. The goal is to be **the fastest SMTP server**. That claim will be made only after measurements others can repeat, with safe and unsafe disk settings always reported together ([docs/benchmarks.md](docs/benchmarks.md)).

## Two databases, one set of features

SQLite and PostgreSQL differ only in how data is stored. **Every feature works the same on both.**

| | SQLite (the default) | PostgreSQL |
|---|---|---|
| Good for | one server, one volume, nothing to look after | several replicas, a managed database |
| `Storage:Backend` | `Sqlite` | `Postgres` |
| `250` is answered | when the operating system has the data (`Sqlite:SyncMode=Off`) | when the data is safely on disk |

How much is kept about each sent message is a setting of its own, `History:Mode`: `Full` (events, search, content for 7 days, resending) or `StatsOnly`, on either database.

You can switch in both directions, by hand and never automatically, from the dashboard or with `mta migrate-storage --to postgres|sqlite`: it checks, stops or drains the queue, copies, verifies and activates, and can be rolled back. Passwords and keys stay encrypted on the way ([docs/design.md §4.6](docs/design.md#46-switching-backends-manual-and-symmetric)).

## Quick start

One Docker image, one command, **no configuration**: it starts on SQLite with everything it needs and is usable at once. Use the version tag of a [release](https://github.com/eggspot/EggMail/releases); `nightly` is the daily build of `main`.

```sh
docker run -d --name eggmail -p 587:5587 -p 465:4465 -p 2525:2525 -p 8443:8443 \
  -v eggmail-data:/data ghcr.io/eggspot/eggmail:v0.1.0-rc.2
docker logs eggmail    # the dashboard administrator password, printed ONCE, between two marker lines
```

Open `https://localhost:8443` (the certificate is self-signed until you set up a real one, and the dashboard says so), sign in as `admin` with the printed password and choose your own when the dashboard asks (the printed one is temporary, and it stays readable in the container log until you do). SMTP submission with AUTH works on 587 (STARTTLS), 465 (implicit TLS) and 2525. The first start creates the data directory and SQLite files, the key ring, the VERP key, the administrator and the certificate; a DKIM key is generated for every sending domain you add.

Then, in the dashboard: add your sending domain (it shows the DNS records to publish; the domain is usable once its DKIM record verifies), create an **SMTP credential** or an **API key** under Credentials, and point your application at port 587 (or `POST /api/v1/messages`).

**With mailboxes**, also publish port 25 for incoming mail and port 993 for mail programs, and switch receiving on: `-p 25:2526 -p 993:4993 -e Inbound__Enabled=true`. Create the mailboxes in the dashboard; their people read mail at `https://<your host>:8443/mail/`.

**Without Docker**, a release has a download for Linux, macOS and Windows, for x64 and arm64: unpack it and run `./mta serve --Sqlite:DataDirectory=./data`.

**For a real server** add three or four variables (the complete list, with what each one maps to, is [The simple environment variables](docs/operations.md#the-simple-environment-variables); the long configuration keys keep working and win):

```sh
docker run -d --name eggmail-prod \
  -p 587:5587 -p 465:4465 -p 2525:2525 -p 8443:8443 -p 80:80 -v eggmail-prod-data:/data \
  -e EGGMAIL_HOSTNAME=mail.example.com \
  -e EGGMAIL_ACME_EMAIL=admin@example.com \
  -e EGGMAIL_DOMAINS=example.com \
  ghcr.io/eggspot/eggmail:v0.1.0-rc.2
```

`EGGMAIL_HOSTNAME` is the name in SMTP greetings, the certificate and the dashboard; together with `EGGMAIL_ACME_EMAIL` it turns on a free, automatically renewed certificate, proved over HTTP-01 on port 80 (the `-p 80:80`: the certificate authority must reach that port of your host name; the built-in listener answers the challenge path and nothing else). `EGGMAIL_DOMAINS` registers your sending domains at the start, `CLOUDFLARE_API_TOKEN` selects the DNS-01 challenge instead (no port 80, wildcards possible), `EGGMAIL_ADMIN_PASSWORD_FILE` lets you choose the administrator password instead of having one generated, `EGGMAIL_RELAY=host:port` adds a smarthost fallback. What you must still do outside the container (DNS records, reverse DNS, outbound port 25, firewall) is [listed in the operations guide](docs/operations.md#what-only-you-can-do-outside-the-container); port 25 is not a submission port ([ports](docs/operations.md#ports)).

**Lost the administrator password?** (Use your own container and volume names.) Create another administrator (SQLite: the server container must be stopped; PostgreSQL: it can run, add your `-e EGGMAIL_DATABASE=...`), then reset or delete the old account in the dashboard:

```sh
docker stop eggmail
docker run --rm -v eggmail-data:/data -e MTA_ADMIN_PASSWORD='a-new-password-1' ghcr.io/eggspot/eggmail:v0.1.0-rc.2 admin create --user rescue
docker start eggmail
```

**With Docker Compose** (the tested file is [`deploy/compose/compose.yaml`](deploy/compose/compose.yaml)):

```yaml
services:
  eggmail:
    image: ghcr.io/eggspot/eggmail:v0.1.0-rc.2
    environment:
      EGGMAIL_HOSTNAME: mail.example.com
      EGGMAIL_ACME_EMAIL: admin@example.com
    ports: ["587:5587", "465:4465", "2525:2525", "8443:8443", "80:80"]   # 80: the certificate authority, HTTP-01
    volumes: ["eggmail-data:/data"]
volumes:
  eggmail-data:
```

**With PostgreSQL**: the same, plus **one** variable, `EGGMAIL_DATABASE` (the tested file is [`deploy/compose/compose.postgres.yaml`](deploy/compose/compose.postgres.yaml)):

```yaml
services:
  eggmail:
    image: ghcr.io/eggspot/eggmail:v0.1.0-rc.2
    depends_on: { postgres: { condition: service_healthy } }
    environment:
      EGGMAIL_HOSTNAME: mail.example.com
      EGGMAIL_ACME_EMAIL: admin@example.com
      EGGMAIL_DATABASE: "Host=postgres;Database=eggmail;Username=eggmail;Password=change-me"   # the only difference
    ports: ["587:5587", "465:4465", "2525:2525", "8443:8443", "80:80"]   # 80: the certificate authority, HTTP-01
    volumes: ["eggmail-data:/data"]
  postgres:
    image: postgres:17
    environment: { POSTGRES_USER: eggmail, POSTGRES_PASSWORD: change-me, POSTGRES_DB: eggmail }
    volumes: ["pgdata:/var/lib/postgresql/data"]
    healthcheck: { test: ["CMD-SHELL", "pg_isready -U eggmail -d eggmail"], interval: 5s, retries: 10 }
volumes:
  eggmail-data:
  pgdata:
```

Ready-made files for Compose and Kubernetes, with parts to add for mailboxes, the spam filter, object storage and a DNSSEC resolver, and a complete k3s setup, are in [`deploy/`](deploy/README.md).

## Documentation

| Document | Contents |
|---|---|
| [docs/operations.md](docs/operations.md) | Running it: every setting, DNS records, mailboxes, backups, monitoring, upgrades |
| [deploy/README.md](deploy/README.md) | The Compose files and Kubernetes manifests |
| [docs/go-live-checklist.md](docs/go-live-checklist.md) | Step by step to a server on the Internet: port 25, reverse DNS, test sends, certificates, first release |
| [docs/api.md](docs/api.md), [docs/integration.md](docs/integration.md) | The HTTP API; building EggMail into your own product |
| [docs/ai-agents.md](docs/ai-agents.md) | Mail for AI programs, and servers without a public address |
| [SECURITY.md](SECURITY.md), [docs/security.md](docs/security.md) | How to report a vulnerability; threats, controls and known gaps |
| [docs/design.md](docs/design.md), [docs/decisions.md](docs/decisions.md), [docs/components/](docs/components/) | How it is built, and why |
| [docs/development.md](docs/development.md) | Building, testing and contributing |
| [docs/benchmarks.md](docs/benchmarks.md), [docs/soak.md](docs/soak.md) | How speed and endurance are measured |
| [docs/release.md](docs/release.md), [CHANGELOG.md](CHANGELOG.md) | How a release is made; what is in it |
| [docs/progress.md](docs/progress.md), [docs/open-questions.md](docs/open-questions.md), [docs/plan.md](docs/plan.md) | What is verified, what is open, the original plan |
| [docs/funding.md](docs/funding.md) | Sponsorship policy |

## Sponsor / Support the project

[![Sponsor eggspot](https://img.shields.io/badge/sponsor-eggspot-ea4aaa?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/eggspot)

EggMail is free and licensed MIT OR Apache-2.0, and stays that way: sponsors get no features and no priority. If it is useful to you, sponsorship helps pay for maintenance, security work (including a future external audit), benchmark hardware and documentation. Details and policy: [docs/funding.md](docs/funding.md).

<!-- The sponsor link works once GitHub Sponsors is enabled for the eggspot organization (see docs/funding.md). -->

## License

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option; copyright eggspot. Owner-decided.
