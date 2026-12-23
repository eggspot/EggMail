# Progress

What exists, what has been shown to work and how, and what has not. Updated in every pull request that changes one of them. **EggMail is not production-ready** until every [quality gate](plan.md#quality-gates) is met.

## Where it stands (2026-12-23)

The server is being rewritten in Rust (decision 134). **The code is written; it has not been compiled, and none of its tests has run.** So nothing on this page is a claim that the Rust server works. The next step is one pass that builds everything, runs every test and fixes what they find. This page then says what ran.

The C# server that came before did run: its tests passed on both databases, and it was driven for minutes at a time with real clients. That shows the design can work. It says nothing about the new code.

| Area | Written | Shown to work |
|---|---|---|
| Protocol packages: SMTP, IMAP, MIME, DKIM, SPF, DMARC, ARC, DSN, DNS, MTA-STS, DANE, TLS reports | yes | no |
| Storage on SQLite and PostgreSQL, switch between them, object storage | yes | no; the PostgreSQL statements have never run |
| Sending: submission, API, delivery, limits, relays, webhooks, suppressions | yes | no |
| Receiving: routes, checks, forwarding, spam filter | yes | no |
| Mailboxes: mail API, IMAP, app passwords, import, setup profiles | yes | no |
| Platform use: admin keys, OpenID Connect, usage, platform events | yes | no |
| AI access: MCP, OAuth, agent keys, approvals, commands | yes | no |
| Gateway for servers without a public address | yes | no |
| Dashboard changed for all of this | yes | no |
| Webmail in English and Vietnamese | yes | no; its look was approved from drawn screens |
| Image, Compose, Kubernetes, downloads for five platforms, release workflow | yes | no; files were only checked for their syntax |
| Fuzz targets, benchmarks, soak | yes | no |

What was checked without building: the workflow and deployment files parse, the shell scripts have valid syntax, the lock files resolve, no dependency is younger than seven days, `npm audit` reports nothing, every setting, metric and API route in the documents exists in the code and the other way round, and every test named in the [security test map](security-test-map.md) exists.

## What no test here can show

These need the owner, another company's system, or time. The steps are in the [go-live checklist](go-live-checklist.md).

- Mail to and from real servers: Gmail, Outlook.com, Yahoo, and how they judge the sender. The stand-ins used in tests follow public documentation, not recorded traffic.
- A certificate from a real authority, and the real Cloudflare API.
- Real mail programs: Outlook, Apple Mail, Thunderbird, phones. Import from real Gmail and Microsoft accounts. The names of Gmail's system folders in Vietnamese, and details of how Microsoft and Google servers behave, were written from memory and have to be compared with real accounts.
- Real AI applications signing in to `/mcp`.
- A real bucket at Cloudflare R2 or AWS S3, and a real OpenID Connect provider.
- An orchestrator with several replicas and a database that fails over.
- Loss of power. What is said about the SQLite sync modes comes from SQLite's documentation.
- Seven days under load ([soak.md](soak.md)).
- Speed on a quiet machine, and a comparison with other servers ([benchmarks.md](benchmarks.md)). There is no number for the Rust server yet.
- An independent security audit.

What the tests replace by doubles, and how far that carries: [testing-offline-coverage.md](testing-offline-coverage.md).

## Known gaps

Things that are deliberately not built are in [open-questions.md](open-questions.md#not-built). Each [component page](components/) ends with its own list.
