# What the offline tests prove, and what they do not

Parts of EggMail talk to systems a test cannot reach from a build machine: other people's mail servers, a real certificate authority, Cloudflare, sign-in providers, Gmail. For those the tests use doubles and local servers. This page says per area what that proves and, as important, what it does **not**, so nobody reads a green build as more than it is. What has actually run is in [progress.md](progress.md).

All of these tests run in `cargo test`. They use loopback addresses, need no Docker, network or administrator rights, and never assert elapsed time (decision 73): waits are signals or polls with a generous limit, and rules about time are checked on a clock the test moves. The tests that need PostgreSQL or Pebble say so when they are skipped ([development.md](development.md#build-and-test)).

## Certificates: ACME and Cloudflare

| Piece | Tested against |
|---|---|
| Ordering and renewing | A certificate authority of our own (`mock_authority.rs`): it speaks RFC 8555 over HTTPS on loopback, checks signatures, nonces and account binding, reads the certificate request, issues real certificates, and can be told to misbehave |
| The same, independently | [Pebble](https://github.com/letsencrypt/pebble), the test server of Let's Encrypt, in CI |
| DNS-01 through Cloudflare | A Cloudflare of our own (`fake_cloudflare.rs`), written from its API documentation |
| Storing, serving, leases, replicas | The real storage on both databases |

**Proven.** For every failure we could think of, the outcome is pinned: what is stored (nothing, when the answer is not the answer to the order), what the dashboard says, how long is waited, and that challenge records are removed. That covers rate limits, bad nonces, damaged answers, refused challenges, orders that never finish, chains that are wrong, incomplete, expired or for other names or keys, and accounts the authority forgot. Renewal happens at the exact instant the rules name, also with the authority's own advice (ARI). Two replicas make one order. The set of served certificates changes in one step.

**Not proven.**

- **Real authorities.** Their wording, `Retry-After` values, limits per domain and account, CAA checks and validation from several places are their own. That our waits (10 minutes doubling to 6 hours) keep an installation within a real authority's limits is a judgement.
- **Real Cloudflare**: exact error codes (we rely on 81057 and 81058 for a record that exists), which status a missing permission gets, limits, and how long a record takes to be visible. `Acme:PropagationDelay` (30 s) is a guess.
- **What we and our own double both misread.** Pebble is the independent check, and it is not a production authority.
- **Account binding keys that work once** (ZeroSSL, Google): our double accepts a key again.
- **HTTP-01 from the Internet**: port 80, IPv6 first, a load balancer in front.
- **A certificate that really ages** for weeks.

Before relying on it, order once from Let's Encrypt staging ([operations.md](operations.md#tls-certificates-and-acme)).

## Remote mail servers

`src/eggmail-delivery/tests/suite` runs the real delivery engine (queue, retry schedule, limits, connections, MTA-STS, DANE, TLS reports, bounces, webhooks) with only the outside replaced:

| Replaced | By |
|---|---|
| Other mail servers | `FakeMailHost`: a small SMTP server that shares no code with ours, so a fault in our server cannot hide one in our client. It can refuse, stay silent, cut the line, or answer nonsense at any point |
| DNS | `StaticDns`: every record type we ask for, with the AD bit per name, failures, and a log of the questions |
| The MTA-STS policy host | Scripted HTTPS answers here; real certificates in the tests of the HTTPS client |
| Certificates | A private authority: valid, expired, for another name, from an unknown authority |
| Time | A clock the test moves; five days of retries take milliseconds |

**Proven:** greylisting and rate limits with the slower schedule; refusals in the shapes large providers document, with a bounce always and a suppression only when the address is the problem; size limits; every way STARTTLS can be missing, refused or broken under each TLS policy; MTA-STS and DANE with matching, wrong, missing and changing data, and what the TLS reports say about them; servers that fall silent at each step, and the `possible_duplicate` mark when the end is unknown; the choice between several mail hosts; reuse of connections; replies that are long, damaged or too many; messages of which only some recipients are accepted; the complete schedule until a message expires.

**Not proven.**

- **What real providers do.** Nothing here says that Gmail or Outlook accept mail from an address, a domain or with a content. The reply shapes are copied from their documentation, not from traffic.
- **Real networks**: loss, delay, firewalls that drop, blocked port 25, reverse DNS.
- **Reputation, blocklists, and the real waiting times of greylisting.**
- **DNSSEC**: `StaticDns` says what the AD bit is. The Unbound smoke test shows that a real resolver sets it.
- **Other TLS libraries**: both ends use `rustls`.
- **Size**: about a hundred messages at a time. The [soak](soak.md) does more.

## Signatures and sender checks

`src/eggmail-dkim/tests/suite` and `src/eggmail-auth/tests/suite`.

- **DKIM**: every signature over many shapes of messages and all four canonicalizations is also judged by `reference.rs`, a second reading of RFC 6376 written only for the tests, which signs again and must reach the same bytes. Tampering must fail in both.
- **Interoperability with MimeKit**: messages signed by MimeKit, and signatures and ARC sets of ours that MimeKit accepted, are kept as files and checked in every run.
- **MIME, addresses, dates and encodings** as MimeKit reads them are kept the same way in `src/eggmail-mime/tests/fixtures`. The differences we chose are listed in [mime.md](components/mime.md#known-differences-from-mimekit).
- **The published examples** of RFC 6376, 7208 (appendix A) and 7489. The signature printed in RFC 6376 A.2 cannot be used: typesetting changed its text. RFC 8617 publishes no keys for its ARC example.
- **Whole receiving scenarios** as files: connection, DNS, a message changed the way a mailing list would, and the expected `Authentication-Results`.

**Not proven:** that a receiver accepts or shows it as we expect, or that records survive a real registrar's form. Ed25519 (RFC 8463) is not implemented.

## The same answers as the earlier server

The first implementation of EggMail was written in .NET. Before it was removed, a small program recorded what it answered; `recorded_answers` in `src/eggmail-fuzz-targets/tests` compares the Rust code with those files (`fuzz/answers`) in every run:

- every saved input of 15 of the 18 fuzz targets: what was parsed, refused, built, sent or decided, field by field;
- normalized host names and mailbox addresses, and the bounce addresses, rewritten senders and hop markers made with given keys and times, so an address signed before still means the same.

**Not compared:** `dane` (its certificates are made fresh in every run), `imap-command` and `imported-mail` (the earlier server had neither), storage, the HTTP API and anything that depends on time. An input added later has no recorded answer, which is fine: its own target still checks it. When the behaviour is changed on purpose, change the recorded answer in the same commit and say why.

## Inbound mail

The `inbound_*` modules of `eggmail-server` start the real server on SQLite and on PostgreSQL. Only the sender, its address, DNS, the clock and the receivers of webhooks and forwards are ours. The checks of webhook signatures are written from the Standard Webhooks specification and share no code with the signer.

**Proven, the same on both databases:** who may receive and with which reply; each DMARC action with each policy; every limit; smuggled commands and injected STARTTLS answers; that nothing is relayed and no bounce goes to a forged sender, judged by the real queue; bounces on the same port; webhook, store, discard and forward, the last with SRS, ARC and the hop limit; retention, erasure and deleted domains; crashes, restarts, a database that drops its connections, and a storage switch in the middle of traffic; that no tenant sees another's mail; that random and hostile input never causes a server error.

**Not proven:** the habits of real senders; the answers and quotas of real blocklists; whether Gmail or Microsoft trust our ARC seal; what sits in front of the server (NAT, load balancers); large volumes.

## Mailboxes, IMAP, import, spam filter

- **IMAP** (`eggmail-imap-server`, and `mail_app_*` in `eggmail-server`) is tested with a client that sends exact bytes, with our own import client and with `async-imap`, a client library of others, on both databases, including random input. A folder of 20,000 messages is part of every run and 100,000 of the accelerated one. **Not proven:** Outlook, Apple Mail, Thunderbird and the phone apps. They must be tried by hand ([go-live-checklist.md](go-live-checklist.md)); each has habits no specification describes.
- **Import** runs against an account of our own that behaves like Gmail, Microsoft and plain servers, with interruptions at every step. **Not proven:** the real services. The names of Gmail's folders in Vietnamese, Microsoft's scopes and the daily limits are from documentation and memory.
- **The spam filter** is a scripted rspamd. The Compose smoke test runs a real one, but nothing measures how much spam gets through.
- **The setup files** for Thunderbird and Apple are compared with their documentation. The Apple profile's signature has not been opened on a device.

## Sign-in, AI programs, object storage, gateway

- **OpenID Connect**: a provider of our own. **Not proven:** Google, Microsoft, Keycloak and others.
- **MCP and OAuth**: the official Rust client library signs in and calls the tools. **Not proven:** the hosted assistants, which connect from the Internet.
- **Object storage**: a bucket of our own that checks signatures the way the published examples of AWS do. A test against a real bucket runs when you name one ([development.md](development.md#build-and-test)). **Not proven** until then: AWS, Cloudflare R2, MinIO, and their limits.
- **The gateway**: two real servers in one test, linked, cut off and joined again. **Not proven:** months behind a home router.

## Accelerated lifecycle and leaks

**This does not replace a real run of several days.** [soak.md](soak.md) puts the real program under load for hours. These tests answer a narrower question: when the clock moves through days, weeks or a year, does every rule about time act at the moment it documents, on both databases, without losing data or growing without end?

| Variable | Meaning |
|---|---|
| `EGGMAIL_ACCEL_SCALE` | Multiplies rounds and days (1 by default, sized for CI) |
| `EGGMAIL_ACCEL_SEED` | Repeats a random run. A failing test prints its seed. Tests of the storage repeat exactly; in tests of the whole server the seed fixes the mail and the crashes but not the order in which threads meet |

The workflow `accelerated` runs everything at scale 10 with a random seed that it prints first: by hand (`gh workflow run accelerated -f scale=10`), and weekly when the repository variable `ACCELERATED_SCHEDULE_ENABLED` is `true`.

| Rule | Where |
|---|---|
| Retention of everything that expires, statistics, usage, `0` = for ever, mailboxes that are purged, Trash and Spam | `retention.rs`, `statistics_lifecycle.rs`, `mail_upkeep.rs` in `eggmail-storage`; `mailbox_purge.rs`, `maintenance.rs` in `eggmail-server` |
| PostgreSQL partitions: made ahead, dropped in time, also after an interruption | `postgres_partitions.rs` |
| The file size of SQLite settles | `sqlite_files.rs`, `sqlite_maintenance.rs` |
| The retry schedule until expiry, one notice also across crashes and with two processes | `queue_lifetime.rs`; `delivery_lifecycle.rs` |
| Sending limits and warm-up across restarts | `runtime_restart.rs`, `sending_limits.rs`, and `eggmail-policy` |
| Certificates over a year, with an authority that is down for days | `certificate_renewal.rs` |
| Backups, keys, sessions, repeated domain checks | `backup.rs`, `bounce_keys.rs`, `domain_lifecycle.rs`, `api_sessions.rs` |
| Random work with crashes: no acknowledged message is lost, each recipient has one final state, a possible duplicate is marked | `crash_loop.rs`, `sqlite_crash.rs`, `postgres_outage.rs`; `chaos.rs`, `replicas.rs` |

**Not proven.**

- **Real time**: timers that drift, a computer that sleeps, a clock that is set.
- **Leaks.** The .NET suite had tests that counted objects between rounds. Here memory is freed by ownership, and what can still grow is a table or a cache that is never cleaned. The caches have limits with tests of their own; the rest is for the soak, which watches memory, descriptors and threads for hours.
- **Power loss.** A crash here is a storage that is dropped without closing, or a killed process. Damage with `synchronous=OFF` after a power failure is not tried.
- **Half-open connections and slow links.**
- **A database of production size.**

## What is still open

Nothing in this document is an independent audit, a run of seven days, or a delivery to a real mailbox elsewhere. Those stay open in [progress.md](progress.md) until they are done.
