# Progress

What exists, what has been shown to work and how, and what has not. Updated in every pull request that changes one of them. **EggMail is not production-ready** until every [quality gate](plan.md#quality-gates) is met.

## Where it stands (2026-12-24)

The server is written in Rust (decision 134). **It builds, and every automated test passes on GitHub Actions**: 7,274 Rust tests on Linux, macOS and Windows (those that need PostgreSQL 17 or the test certificate authority Pebble on Linux only), 1,105 tests of the web apps, and 158 tests in Chromium against the real server ([run 51707602116](https://github.com/eggspot/EggMail/actions/runs/51707602116)). One test is skipped, because it needs a real bucket.

It has not sent or received one message on the open internet, and nobody has used it for real mail. The tests show that the code does what its authors expect.

| Area | Written | Shown to work by |
|---|---|---|
| Protocol packages: SMTP, IMAP, MIME, DKIM, SPF, DMARC, ARC, DSN, DNS, MTA-STS, DANE, TLS reports | yes | tests, answers recorded from the earlier .NET server, fuzzing |
| Storage on SQLite and PostgreSQL, switch between them, object storage | yes | tests on both databases, crashes included; object storage against a stand-in, not a real bucket |
| Sending: submission, API, delivery, limits, relays, webhooks, suppressions | yes | tests against stand-ins for other mail servers |
| Receiving: routes, checks, forwarding, spam filter | yes | tests; rspamd itself in the Compose smoke test |
| Mailboxes: mail API, IMAP, app passwords, import, setup profiles | yes | tests; no real mail program has been connected |
| Platform use: admin keys, OpenID Connect, usage, platform events | yes | tests against a stand-in for the sign-in service |
| AI access: MCP, OAuth, agent keys, approvals, commands | yes | tests; no real AI application has been connected |
| Gateway for servers without a public address | yes | tests with two servers |
| Company administration: people, limited administrators, groups, second step, own sign-in service, SCIM, audit log | yes | tests against stand-ins; no real Entra ID, Okta or Google Workspace has been connected |
| Protection: company rules, quarantine, ClamAV, retention, legal hold, search and export, DMARC reports | yes | tests against a stand-in for ClamAV |
| Contacts and calendars with CalDAV and CardDAV, sharing, invitations | yes | tests; no real phone or calendar program has been connected |
| Notifications of the browser | yes | the encryption vector of RFC 8291 and a stand-in push service; no real one |
| Dashboard and webmail (English and Vietnamese) | yes | tests in Chromium, light and dark, desktop and phone |
| Image for amd64 and arm64, Compose (SQLite, PostgreSQL, mailboxes with rspamd, Unbound), Kubernetes | yes | smoke tests of the amd64 image ([run 51470343949](https://github.com/eggspot/EggMail/actions/runs/51470343949)) |
| Downloads for Linux, macOS and Windows (x64 and arm64) | yes | the release workflow starts each on its own system, signs in, sends and delivers mail, and publishes nothing when one fails; the static Linux programs also start on Alpine, Debian 11 and AlmaLinux 8 |
| Fuzz targets | yes | all 23 for 200 seconds each, about 150 million inputs, no defect in a parser ([run 51597185689](https://github.com/eggspot/EggMail/actions/runs/51597185689)); one run stopped at a mistake in a check, which is corrected, and that target and the changed calendar ran clean for 400 seconds more ([run 51600449878](https://github.com/eggspot/EggMail/actions/runs/51600449878)) |
| Tests at ten times their size | yes | passed ([run 51476365236](https://github.com/eggspot/EggMail/actions/runs/51476365236)) |
| Benchmarks | yes | first numbers on shared runners ([benchmarks.md](benchmarks.md)); not good enough to publish or compare |
| Soak | yes | one hour on each database, passed ([soak.md](soak.md#runs-so-far)); not the seven days yet |

## What no test here can show

These need the owner, another company's system, or time. The steps are in the [go-live checklist](go-live-checklist.md).

- Mail to and from real servers: Gmail, Outlook.com, Yahoo, and how they judge the sender. The stand-ins used in tests follow public documentation, not recorded traffic.
- A certificate from a real authority, and the real Cloudflare API.
- Real mail programs: Outlook, Apple Mail, Thunderbird, phones, also for calendars and contacts. Import from real Gmail and Microsoft accounts. The names of Gmail's system folders in Vietnamese, and details of how Microsoft and Google servers behave, were written from memory and have to be compared with real accounts.
- Real AI applications signing in to `/mcp`.
- A real bucket at Cloudflare R2 or AWS S3, and a real OpenID Connect provider, directory, virus scanner and push service.
- An orchestrator with several replicas and a database that fails over.
- Loss of power. What is said about the SQLite sync modes comes from SQLite's documentation.
- Seven days under load ([soak.md](soak.md)).
- Speed on a quiet machine, and a comparison with other servers ([benchmarks.md](benchmarks.md)).
- An independent security audit.

What the tests replace by doubles, and how far that carries: [testing-offline-coverage.md](testing-offline-coverage.md).

## Known gaps

Things that are deliberately not built are in [open-questions.md](open-questions.md#not-built). Each [component page](components/) ends with its own list.
