# EggMail design

How the parts fit together and why. Single choices and their reasons are in [decisions.md](decisions.md), how each part behaves is in [components/](components/), and what an operator sets is in [operations.md](operations.md). What has been verified is in [progress.md](progress.md). The section numbers are stable, because decisions and code reviews cite them.

## 1. Goals and scope

EggMail is an open-source mail server you host yourself. It is one program and one image that does four jobs:

- **Sending** for applications: SMTP submission, an HTTP API, delivery with retries, delivery tracking, webhooks, suppressions.
- **Receiving** for the domains of its tenants: routes to a webhook, another address, a stored message, a mailbox or nothing ([section 11](#11-inbound-mail)).
- **Mailboxes** for people: a webmail, an HTTP API for apps, IMAP and SMTP for other mail programs, import of old mail ([section 12](#12-mailboxes)).
- **AI agents** as users of mail, with rights a person sets, over MCP or the command line ([section 13](#13-ai-agents)), and a way to have mail on a computer without a public address ([section 14](#14-servers-without-a-public-address)).

It serves many tenants, and another product can run it: provision domains and people through the API, sign its own users in, and read what each of them uses ([integration.md](integration.md)).

**Principle 1: the storage backend changes nothing but storage.** SQLite and PostgreSQL are a choice of where data lies. Every feature behaves the same on both, and every feature is tested on both.

**Principle 2: performance is a permanent goal on both backends.** The first aim is the time and memory to *accept* a message; delivery is reported apart. Nothing is claimed without a measurement others can repeat ([benchmarks.md](benchmarks.md)).

**Principle 3: accepted mail is not lost by us.** A `250` or `202` is given after the message is stored, as safely as the configured sync mode promises, and every crash window is chosen so that it can cost history or cause a duplicate, never a message.

Not goals: a mobile app of our own, calendars, contacts synchronisation with other servers, POP3, content filtering beyond an optional rspamd and DNS blocklists.

## 2. Architecture

### 2.1 Build boundary

The mail protocols are our own code: SMTP server and client, IMAP, MIME, DKIM, SPF, DMARC, ARC, DSN and ARF, MTA-STS, TLS-RPT, DANE and the DNS client. These packages may use only the few libraries that decision 135 names (the async runtime, byte handling, cryptography, TLS), and a test reads every manifest to hold them to it. `unsafe` is forbidden in all packages.

Why our own: performance and hostile input are the reasons this project exists, and both are easier to reason about when a parser is small, does no input or output, and is fuzzed directly. Elsewhere libraries are welcome: the database drivers, the HTTP server, ACME, MCP.

One thing comes from outside on purpose: DANE needs a resolver that validates DNSSEC, so it uses an Unbound on the same host. The DNS client does not validate.

### 2.2 Layout

```
src/
  eggmail-core                 ids, clock, addresses, secrets that do not print
  eggmail-dns                  packets, transport, cache, MX lookup
  eggmail-mime                 parse and build messages
  eggmail-dkim                 sign and verify
  eggmail-auth                 SPF, DMARC, ARC, Authentication-Results
  eggmail-dsn                  bounces, complaints, signed return addresses
  eggmail-tls                  MTA-STS, DANE, TLS reports, outbound TLS decisions
  eggmail-smtp-protocol        commands, replies, end of data; no input or output
  eggmail-smtp-server          listeners and sessions
  eggmail-smtp-client          outbound connections and their pool
  eggmail-imap-server          IMAP for mail programs
  eggmail-http-client          the one HTTPS client, with its address rules
  eggmail-storage              both databases
  eggmail-storage-portability  the bundle and the switch between databases
  eggmail-objects              S3-compatible object storage
  eggmail-policy               retries, limits, routes, warm-up, who may send as whom
  eggmail-delivery             the delivery engine
  eggmail-webhooks             signing, address guard, dispatch
  eggmail-import               reading old mail from IMAP accounts and archives
  eggmail-gateway              mail for servers without a public address
  eggmail-mcp                  tools for AI programs
  eggmail-observability        metrics, logs, traces
  eggmail-server               the program `mta`: configuration, HTTP API, wiring
  eggmail-bench, eggmail-fuzz-targets, eggmail-testkit
dashboard/  webmail/  web-shared/     the two web applications and what they share
fuzz/  bench/  deploy/                fuzzing, measurements, Compose and Kubernetes
```

Dependencies point one way: the server knows the parts, the parts do not know the server. A part that needs something from outside (time, DNS, a connection, a message handler) takes it as a trait, which is also how tests replace it.

### 2.3 One process

Everything runs in one process with one async runtime. Blocking work has its own threads: one writer per SQLite file, password hashing, and large cryptographic jobs. Tasks are supervised: one that fails is started again with a growing pause, and health says so.

At the start the web server listens first, then the storage opens, then mail is accepted. At the stop it is the other way round: refuse new mail, let deliveries in progress finish within the grace period, write what is in memory, close.

## 3. SMTP and performance

- **Smuggling cannot start here.** Only CR LF ends a line and only CR LF `.` CR LF ends a message. A bare CR, LF or NUL is refused and the connection closed. What is sent never contains one either.
- **STARTTLS starts clean.** Bytes that arrive before the handshake close the connection, and the session forgets everything it heard in clear text.
- **Memory is bounded.** Every session has a limit for a line and a message, and all sessions together share a budget of bytes; over it the answer is `452`.
- **One commit for many messages.** Writers take what is waiting into one transaction, so the cost of a commit is shared under load and a single message still does not wait long.
- **Allocations are counted.** A test run compares what accepting a message allocates with a recorded baseline and fails above it (decision 146).

Details: [smtp.md](components/smtp.md), [delivery.md](components/delivery.md).

## 4. Storage

### 4.1 Backend and history are two settings

| Setting | Values | Meaning |
|---|---|---|
| `Storage:Backend` | `Sqlite` (default) or `Postgres` | where data lies |
| `History:Mode` | `Full` (default) or `StatsOnly` | how much is remembered about each sent message |

Any combination works, and the defaults of every setting that changes behaviour are the same on both backends. SQLite is the default so that one container starts without a database beside it.

`Full` keeps recipients, events and content of sent mail, for a limited time. It is the default because delivery tracking is what an application expects from a sending service. `StatsOnly` keeps only counters and a short list of recent events without content: less disk and no personal data. Pages and API calls that need the history then say that it was not recorded ([5.2](#52-api-behavior-when-history-is-not-recorded-or-has-expired)). Mailboxes and received mail do not depend on this setting.

### 4.2 Backend characteristics (not feature differences)

| | SQLite | PostgreSQL |
|---|---|---|
| Replicas | one process owns the files | several share the work |
| High availability | none; backups | that of your PostgreSQL |
| Writes | one writer per file, grouped commits | many at the same time |
| Where | a local disk, never a network file system | a server |
| Expired history | deleted in small steps | whole days dropped |
| One change across parts | ordered steps that can be repeated | one transaction |
| Power loss with the defaults | can damage the files | safe |

### 4.3 PostgreSQL backend

One database and up to three logins: the owner makes the schema and the partitions, the server's own login can only read and change rows, and a read-only login serves searches with a time limit. One database is kept because one transaction must cover the queue, the history and the webhooks. Work is claimed with `FOR UPDATE SKIP LOCKED`. When the database is away, senders hear "try again" and the server goes on when it is back. See [storage.md](components/storage.md#postgresql).

### 4.4 SQLite backend

Five files, each with its own writer: configuration, queue, statistics, history and mail. Separate files keep a slow job in one from holding up the others.

**The default sync mode is fast, not safe against power loss.** With `Sqlite:SyncMode=Off` a `250` means the message was handed to the operating system. A killed process or container loses nothing. If the operating system crashes or the power fails, SQLite's documentation says the database [might become corrupted](https://www.sqlite.org/pragma.html#pragma_synchronous): not only the last messages, but the file. `Normal` cannot damage it and may lose the last moments; `Full` keeps everything acknowledged. The configuration file is always written with `Full`, because it holds keys. The owner chose this default for speed; the server says so in the log at each start, in health, in a metric and in a banner of the dashboard.

**A damaged file is put aside, not deleted.** Each start checks the files. One that fails goes to `quarantine/`, an empty one takes its place, and health reports it.

**There is no speed limit of our own.** When the disk is slower than the mail, callers wait. The dashboard shows storage pressure and suggests a faster disk or PostgreSQL; nothing ever switches by itself.

### 4.5 Statistics

Counters per hour and day, tenant, sending domain and recipient domain, on both backends and in both history modes. Only the largest recipient domains of a tenant are kept by name, the rest count as `other`, and the number of series per hour has a ceiling. So the size stays predictable. What each tenant, domain and mailbox stores is counted apart (decision 123).

### 4.6 Switching backends: manual and symmetric

Moving from SQLite to PostgreSQL or back is something a person starts, and it works the same in both directions. The rules it follows:

- **Nothing is ever deleted at the source.** It stays as it was until a person finishes the switch.
- **Only one side sends.** Before the copy the source is fenced; it stays silent even after a restart, until a rollback.
- **Everything is checked.** Rows are counted and digests compared before the new side may start.
- **Secrets travel encrypted** under a passphrase, and are encrypted again with the key of the target.
- **The deployment is yours.** Where the server finds its database is set by you, so the switch either changes the file it manages itself or prints what you must change.

The operator chooses to wait until the queue is empty or to move what is waiting. Moving can deliver a message twice only when a delivery was cut off after its last byte, and that message is marked. After activation the way back is a switch in the other direction. Steps and formats: [switch.md](components/switch.md).

### 4.7 Bodies in object storage

Message bodies are the large part of a mail server's data. With `ObjectStorage:*` they lie in an S3-compatible bucket and the database keeps the rest. The database is always written first and deletes last, so a restored database still finds its mail. Everything is encrypted before it leaves the server. The queue does not use the bucket, so mail flows while it is away (decision 119).

## 5. History and content retention

The message is delivered exactly as it was accepted, because applications may have signed it. It is kept unchanged until every recipient is final. What stays afterwards is a separate copy: subject, text, HTML and a list of the attachments, and the attachments themselves only when that is allowed by the server and wanted by the tenant or the request. Bodies are shown in a sandboxed frame without scripts.

### 5.1 Retention knobs and unlimited retention

**`0` means "keep for ever"**, for every retention setting except the content of sent mail. Then nothing is cleaned up, and the dashboard warns. The values are in [operations.md](operations.md).

`Content:RetentionDays` accepts only 6 to 30. It must outlive the queue, which holds a message for 5 days, and content is the personal and the large part, so it always ends. Who wants none uses `Content:Mode=None` or `History:Mode=StatsOnly`.

### 5.2 API behavior when history is not recorded or has expired

| Situation | Answer |
|---|---|
| `StatsOnly`, anything about one message | `410` `history_not_recorded` |
| the message is known, its content has expired | `200` with `content.state = "body_expired"`; the content itself and a resend: `410` `body_expired` |
| unknown, or older than the metadata is kept | `404` `message_not_found` |
| resend, but the attachments were not stored | `409` `attachments_not_stored` |
| content is missing although it should be there | `500` `body_missing` |

`410` and not `404`, because a server that records nothing cannot say that a message does not exist. Clients can ask `GET /capabilities` first.

## 6. Webhooks

[Standard Webhooks](https://github.com/standard-webhooks/standard-webhooks/blob/main/spec/standard-webhooks.md): signed with HMAC-SHA256 over id, time and body, at least once, in no order. The event is written in the same step as the result it reports. A failed attempt is repeated after 5 s, 5 min, 30 min, 2 h, 5 h, 10 h and 10 h. `410` switches the endpoint off, and so do 5 days without a success.

A webhook address is chosen by a tenant and called by the server, so it is treated as an attack: HTTPS only, the resolved addresses are checked and connected to directly, redirects are not followed, and private networks are refused unless the operator allows them.

An installation can also send platform events (domains, mailboxes, usage) to the product that runs it (decision 128).

## 7. Network, TLS and ports

### 7.1 Listeners

| Public port | Container port | What | Default |
|---|---|---|---|
| 587 | 5587 | submission, STARTTLS | on |
| 465 | 4465 | submission, TLS from the start | on |
| 2525 | 2525 | submission where networks block the others | on |
| 25 | 2526 | mail from other servers: bounces, and received mail with `Inbound:Enabled` | bounces |
| 993 | 4993 | IMAP for mail programs, TLS from the start | on |
| 80 | 80 | only the answers a certificate authority asks for | only with ACME over HTTP-01 |
| not published | 8080 | dashboard, webmail and API without TLS, probes | on |
| 8443 or 443 | 8443 | dashboard, webmail and API | on |
| not published | `Api:AdminKeyPort` | the API for a platform's admin keys, on a port of its own | off |

High container ports need no privileges. Passwords are accepted only after TLS. The API over HTTPS works where every mail port is blocked.

### 7.2 Outbound

Mail goes directly to the receiver's server on port 25. A chain of relay servers can be set for a domain or for everything; it is opt-in, because a relay changes the sending address and with it SPF. The next route is tried when one cannot be reached, never when it refuses the content.

### 7.3 TLS

TLS 1.2 or later. Certificates and the ACME account are in the database, so all replicas serve the same one, find a new one within seconds, and only one of them renews. A mounted certificate wins over all others. A server without any makes one for itself and says so.

To other servers TLS is used when offered; a domain can demand more, and MTA-STS and DANE are followed. Each attempt records what was used and why. Details: [tls.md](components/tls.md), [acme.md](components/acme.md).

## 8. Domain verification

A domain may send when two DNS records are in place: the DKIM key, which proves control, and the return path, which brings bounces back. SPF, DMARC, the bounce domain's MX, reverse DNS, MTA-STS and TLS-RPT are shown with their state and never block. Receiving and mailboxes need a verified domain too: an MX record proves nothing about who owns a domain.

States: `pending`, `verifying`, `verified`, `temporary_failure`, `failed`. A verified domain that fails two checks in a row keeps sending for 72 hours before it stops. Keys rotate in overlap, so there is always a published key for mail on its way. Records and checks: [dkim.md](components/dkim.md), [policy.md](components/policy.md#domain-checks).

## 9. Security

[security.md](security.md) describes threats and answers, and the [test map](security-test-map.md) names the test behind each.

### 9.1 Secrets

What must be read again (DKIM and TLS keys, webhook secrets, relay passwords, the ACME account) is encrypted with a key ring in the database; the ring itself is wrapped by a certificate or a key kept outside it (decision 137). What only has to be recognised (API keys, tokens, sessions) is stored as a digest, passwords as a slow hash. Nothing of it appears in logs.

### 9.2 In-house security review

Every security-relevant change has a regression test and a line in the test map. Every parser is fuzzed. Attack suites cover smuggling, STARTTLS injection, open relay, tenant isolation over every route, SSRF, hostile content and resource limits. This is our own work: **no independent party has reviewed EggMail**, and one should before it carries mail that matters ([go-live checklist, step 6](go-live-checklist.md#6-commission-an-independent-security-audit)).

### 9.3 Dashboard supply chain

Few direct dependencies, exact versions that are at least seven days old, installs without scripts, signature checks, a strict Content-Security-Policy, and only the built files in the image. The webmail follows the same rules.

## 10. Deployment

One image for everything ([release.md](release.md)), and downloads for five platforms. With SQLite: one container and one local volume. With PostgreSQL: any number of replicas beside a database. Compose files, Kubernetes manifests and what each setting there is for: [deploy/README.md](../deploy/README.md).

Liveness and readiness are separate: a server whose database is away stays alive, is not ready, and tells senders to try again. Metrics are served as Prometheus text or sent with OTLP; logs are one JSON object per line.

Whether mail reaches the inbox also depends on things no program can do: the reputation of the address, reverse DNS, an open port 25, and someone who reads complaints.

## 11. Inbound mail

### 11.1 Scope

With `Inbound:Enabled` the port-25 listener takes mail for domains whose tenants switched it on, checks where it came from, and hands each recipient to one route. It never answers a sender after the message was accepted.

### 11.2 How a message flows

```
 other server --25--> RCPT   whose is this address? nobody's: 550, nothing stored
                      DATA   size, line endings, time
                      check  SPF, DKIM, DMARC, ARC, rspamd if configured
                      stamp  Received, Authentication-Results
                      store  a copy per recipient, all or none          then 250
                             |
                      route  webhook | forward | store | discard | mailbox | linked server
```

If the connection breaks after the commit and before the sender reads the `250`, the sender tries again and the message arrives twice. SMTP has no way around that, and removing duplicates by `Message-ID` would drop mail that people repeat on purpose.

### 11.3 Enabling a domain

Per domain, off by default, and only for a verified one. Otherwise the first tenant to add a domain could read its owner's mail as soon as its MX points here.

### 11.4 Listener

Every answer that refuses is given while the sender is connected: an unknown domain or address, a full quota, too many messages, a size over the limit. So there is never a bounce to a forged sender. `postmaster` of a receiving domain is always accepted. One transaction carries one kind of recipient (bounces, forwarded bounces, or inbound), so the strict rules for one never touch the other.

Limits exist per domain, per client address, per tenant and per transaction. A tenant can lower a limit of the server, never raise it. The numbers are in [operations.md](operations.md#inbound-mail).

**The client's real address must reach the server,** because SPF, blocklists and limits use it. Behind address translation all senders look alike.

### 11.5 Verification

DMARC is judged for the domain a mail program would show; a message whose `From` could be read in two ways fails it (decision 105). SPF or DKIM alone never refuse a message. A domain chooses what a DMARC failure does: record, mark, or refuse when the sender's policy says so. A message for several domains is refused only when all of them want that.

A chain of ARC seals helps only when its last seal is from someone the operator trusts. Verdicts in the message that claim to be ours are removed before ours are added. The work has a time limit and a fixed number of places, shared fairly between client addresses, and a server that is out of places asks the sender to come back.

### 11.6 Data model

One row and one copy per recipient, so what one tenant deletes never belongs to another. The transaction is stored as a whole or not at all. Routes are tried in their order, and the first that matches wins: no hidden ranking.

### 11.7 Route actions (executed by a worker after the `250`)

- **Webhook:** the parsed message as JSON, or the message itself, signed like every other webhook. Attachments are listed with an address and fetched with a key, not sent along.
- **Forward:** through the normal queue, with its retries, limits and suppressions. The envelope sender is rewritten with SRS so that SPF holds; the message is unchanged apart from a seal and a loop marker, so the original DKIM signature still counts. A bounce of a forward ends here and is not sent on.
- **Store:** kept for the API and the dashboard.
- **Discard:** only the fact that it came is kept.
- **Mailbox:** delivered to the folders of a person ([section 12](#12-mailboxes)).
- **Linked server:** held for a home server ([section 14](#14-servers-without-a-public-address)).

A failed action is tried again on a schedule, then shown as failed, where a person can retry it. The route that applies is the current one, so fixing it fixes the retry. Details: [delivery.md](components/delivery.md#inbound-route-actions).

### 11.8 Retention

Days per domain, up to a ceiling of the operator. Mail whose action has not finished is kept until it has, or until its last possible retry.

### 11.9 What is not done

No automatic answers, no reports to the domains that sent mail, no PROXY protocol ([open-questions.md](open-questions.md)).

## 12. Mailboxes

**One number per change.** Each change of a mailbox gets the next number of that mailbox. The webmail, apps and IMAP all ask for what changed since a number, so everything they show agrees and none has to read a folder again. Waiting for news is one held request, or `IDLE` in IMAP.

**One message, many places.** A body is stored once and folders point at it. Storage used counts every copy in full, so that nobody's quota depends on what others keep.

**Access is a list,** not a property of the mailbox: a mailbox can belong to a person and be shared with others, with rights to read, to write and to send as it.

**Clients.** The webmail at `/mail` uses the same API that apps use, so an app can do all it does ([api.md](api.md)). Other mail programs use IMAP and SMTP with an app password, which can be ended without touching the person's password; setup profiles for Apple and Microsoft programs save typing. Old mail comes in from another IMAP account or an archive, can be interrupted, and never arrives twice.

**Hostile mail.** HTML is cleaned and shown in a frame without scripts, and pictures from outside load only on request. Details: [webmail.md](components/webmail.md), decisions 124 to 130.

**Signing in.** With a password of this server, or with an account elsewhere through OpenID Connect (decision 121). The two are linked by an id, never by an address someone could claim.

## 13. AI agents

An AI program is connected by a person to one of their mailboxes, and gets less than the person has: read, prepare drafts, or send. "Send" can require that a person approves each message. A limit of messages per day holds whatever the program asks for, and everything it did is listed and can be ended at once.

Mail is written by strangers, and an AI reads it. So the tools mark every text from a message as data from outside, the rights are enforced by the server and not by the instructions given to the model, and the program never sees passwords or keys. The same server is reached with MCP over HTTPS with OAuth, with a key, or with `mta mail` on a command line. See [ai-agents.md](ai-agents.md), decisions 131 and 132.

## 14. Servers without a public address

Mail between servers needs a public address, an open port 25 and a reputation. A computer at home has none of them. A server that has them can act as **gateway** for one that does not (decision 133):

- The home server asks over HTTPS and holds the request open; it needs no open port.
- The gateway receives mail for the linked addresses, seals it for the home server, holds it for a limited time and hands it over. What was not confirmed is offered again.
- The home server sends through the gateway, which signs for the domain and counts against its limits.
- A person approves the link in the browser and can end it. Held mail then goes back to its senders.

`mta connect` sets this up. People without a domain can get an address in a domain the operator offers; those may only write to people who wrote to them first, which keeps a shared domain usable.
