# Changelog

All notable changes to EggMail are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and this project adheres to
[Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The newest version is a release candidate, `0.1.0-rc.2`. [docs/progress.md](docs/progress.md) states exactly what is verified and what is
not: it has not exchanged mail with real servers on the internet yet, so do not trust it with mail you cannot lose. Changes made on the
way to it, and defects found and fixed before anyone could have them, are in the history of the repository.

How it is used: every pull request that changes behaviour adds a line under `Unreleased`. Cutting a release moves the `Unreleased`
entries to a new `## [X.Y.Z] - YYYY-MM-DD` section in the same pull request that sets the version in `Cargo.toml`. The release
workflow refuses a stable tag without a non-empty section for that exact version and publishes the section as the GitHub Release notes
(see [docs/release.md](docs/release.md)).

## [Unreleased]

### Fixed

- Blanks around the display name of a sender or recipient are left out, a wide space (U+3000) included.

## [0.1.0-rc.2] - 2026-12-25

### Added

**For companies** (157)

- People, groups with moderators, and administrators with only some rights, in the dashboard and the API. A person and their mailbox are
  made in one step, and many people at once from a list or a CSV file.
- A second step at sign-in with authenticator apps, passkeys and recovery codes, for one person or for everybody (158). The list of own
  sessions, and signing out elsewhere.
- Sign-in with the company's own OpenID Connect service, and SCIM 2.0 for its directory (159).
- Rules for all mail of a company, blocked and trusted senders, dangerous files, a virus scanner (ClamAV) and a quarantine (160, 161).
- Retention, legal holds, search and export over the mail of a company, and an audit log of every change and sign-in (162, 163).
- DMARC reports about the domains of a company are received and shown; reports about received mail can be sent
  (`Inbound:SendDmarcReports`).
- Sending addresses of their own for tenants (170).

**For people**

- Rules, automatic replies, forwarding, blocked and trusted senders (164).
- Labels, snoozing, sending later, templates, a chosen time to undo (165).
- Contacts, calendars, invitations and free times, in the webmail and over CalDAV and CardDAV (166). A change of one day of a series, or
  of a day and all later ones, reaches the guests as just that, and is answered as just that.
- Calendars and contacts are shared with colleagues, for reading or for changing, in the webmail and on their phones (172).
- Notifications of the browser, read receipts, unsubscribing with one click, a mark on mail from outside the company (169).
- Events are found by their words, in the webmail and with `GET /mail/calendar-events?q=`.
- An AI that may sort mail can also add labels and put messages off until a time.
- Outlook finds the servers itself (Autodiscover), and the Apple profile sets up calendars and contacts.

**For operators**

- PROXY headers from load balancers on the mail ports (`Smtp:TrustedProxies`, `Imap:TrustedProxies`) (168).
- A second DKIM signature with Ed25519 (167), and one-click unsubscribing made by the server (`one_click_unsubscribe`).
- `Api:RequireSecondFactorForAdmins`; Compose and Kubernetes files for ClamAV.

### Changed

- SQLite databases are copied to `backups/` before a new version changes their tables (`Sqlite:CopyBeforeUpgrade`).

- The dashboard has a new look that follows the webmail: pages in groups, a side of the operator for the server, row actions in a menu,
  an overview that says what waits, an audit log in sentences, and pages that fit a phone. The webmail switches between mail, calendar and
  contacts at the top of its left column; the calendar has a small month and lists, contacts have a page for each person (173).
- A change is carried out whole when the browser or program that asked for it leaves before the answer (174).
- Warnings about the server are shown on its status page and on the overview of the operator, no longer above every page and the sign-in.

- The dashboard and the webmail are drawn by code of our own instead of Preact: a change updates only the place that shows it, and long
  lists keep only the rows near the visible ones. Settings, connecting and the composer of the webmail are loaded shortly after the start
  instead of with it (156).

### Fixed

- The image tag of a release candidate is the one the guides name, with the `v`. The image of the first one is `ghcr.io/eggspot/eggmail:0.1.0-rc.1`.
- A server that stopped while a delivery began to ask for a policy or a DNS record could wait for ever.

## [0.1.0-rc.1] - 2026-12-24

The numbers in brackets are entries of [docs/decisions.md](docs/decisions.md).

### Added

**Sending**

- SMTP submission on 587, 465 and 2525 (STARTTLS, implicit TLS, AUTH, pipelining, `BDAT`, `SMTPUTF8`), and `POST /api/v1/messages`.
- Delivery to the recipients' mail servers or through relay routes, with a retry schedule, circuit breakers, limits per destination,
  sending caps and domain warm-up. A relay route can belong to sending domains, whose mail then uses no other way (133).
- Tenants share the delivery workers, so a large mailing of one does not delay the mail of the others (153).
- DKIM signing, a return path per sending domain, MTA-STS, DANE and TLS reports.
- Every delivery is recorded: events, bounces, complaints, content for a few days, resending and cancelling. Signed webhooks tell your
  application.
- Bounce addresses are signed with keys that rotate, or at once when one leaked (110, 111). A bounce or complaint counts only when it
  fits a message that was really sent (112, 113, 118).

**Mailboxes**

- Mailboxes with aliases, `+tags`, several people per mailbox, quotas and restoring within 30 days (124).
- A webmail at `/mail` in English and Vietnamese: conversations, search, drafts, attachments, undo, live updates, keyboard shortcuts,
  phone and desktop, light and dark (127).
- IMAP on port 993 and sending with app passwords for other mail programs, with DNS records, Thunderbird's autoconfig and a signed
  Apple profile to set them up (129).
- Import from an IMAP account, a Microsoft account or files (mbox, eml, ZIP, Google Takeout), which can be repeated (130).
- A mail API for apps of your own, with access tokens for one person (126).
- Spam filtering with rspamd, which learns from what people move into and out of Spam (125).
- AI programs can use mail over MCP at `/mcp`, `mta mcp` or `mta mail`. Each connection has its own rights, sending waits for approval
  unless the person chose otherwise, and an activity list shows what was done (131, 132; [docs/ai-agents.md](docs/ai-agents.md)).

**Receiving for programs**

- Per domain: SPF, DKIM, DMARC and ARC checks and routes to a webhook, a forward (with SRS and ARC), a store or nothing (95 to 98, 103).

**Running it**

- SQLite (one container, one volume) or PostgreSQL (several replicas), with the same features, and a switch between them in both
  directions with a rollback (14, 144).
- Starts without any configuration; a few `EGGMAIL_*` variables cover a real server (90). Certificates from Let's Encrypt or any other
  ACME authority, over HTTP-01 or DNS-01 (87).
- A dashboard for tenants, domains with their DNS records, users, mailboxes, credentials, messages, webhooks, usage and settings.
- Message bodies in an S3-compatible bucket, encrypted before they leave the server (119, 122).
- Accounts are made by an administrator or by an integration, never by signing up, and every address is on a domain the company proved to
  own (155).
- Admin keys for a system that manages tenants, users and mailboxes, and signed platform events for it (120, 128).
- Sign-in with an OpenID Connect provider, and "Keep me signed in" (121, 145).
- Usage per tenant, domain and mailbox with daily totals, and quotas per tenant and mailbox (123).
- Running without a public address: `mta connect` links the server to another EggMail that receives and sends for it (133).
- `Dashboard:TrustedProxies` for servers behind a reverse proxy (142).
- Metrics for Prometheus and OpenTelemetry, health checks, JSON logs.
- A container image for amd64 and arm64, downloads for Linux (static), macOS and Windows on x64 and arm64, Compose files and Kubernetes manifests with a complete
  k3s setup ([deploy/README.md](deploy/README.md)).

### Changed

The server is written in Rust (134). Compared with the earlier nightly images:

- There is no upgrade from them: the database schema and the bundle format (2.0.0) are new. Start with an empty volume.
- A setting the server does not know, or a value it cannot use, stops the start with exit code 2 and names the setting. A blank value
  means the default (143).
- `mta self-test`, `Startup:RequireUnicodeSupport` and `Secrets:KmsProvider` plug-ins are gone; nothing takes their place, because the
  program carries everything it needs.
- A data directory that is in use ends every command with exit code 3.
- The API answers `503` while the server is stopping or a switch has stopped the intake; it used to accept messages then.
- DKIM keys that sign need at least 2048 bits, and an uploaded certificate needs a subject alternative name.
- Metrics of the .NET runtime are gone; `mta_process_*`, `mta_runtime_*` and `mta_storage_postgres_*` are new.

### Security

- [docs/security.md](docs/security.md) describes the threats and the controls, and [docs/security-test-map.md](docs/security-test-map.md)
  names the test for each.
- No independent security audit has been done yet. Report problems as described in [SECURITY.md](SECURITY.md).

[Unreleased]: https://github.com/eggspot/EggMail/compare/v0.1.0-rc.2...main
[0.1.0-rc.2]: https://github.com/eggspot/EggMail/compare/v0.1.0-rc.1...v0.1.0-rc.2
[0.1.0-rc.1]: https://github.com/eggspot/EggMail/releases/tag/v0.1.0-rc.1
