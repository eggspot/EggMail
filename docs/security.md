# Security model

Status of the security work, written to be checked against the code and the tests. **No independent audit has been done.** Items marked *gap* are not implemented or not verified. [security-test-map.md](security-test-map.md) maps every threat below, and every finding of our own reviews, to the automated test that guards it.

The server is written in Rust. `unsafe` code is forbidden in every package of ours (a lint of the workspace, checked by a test), so a mistake in a parser of ours ends in a wrong answer or a stopped task, not in overwritten memory. The libraries underneath (cryptography, SQLite, the async runtime) do contain such code.

## Trust boundaries and what protects them

| Boundary | Threats | What protects it |
|---|---|---|
| **SMTP in** (submission, bounces, port 25) | Spoofing, tampering, overload, open relay | Only CRLF ends a line, and one state machine recognises the end of data, so smuggling variants are refused; bare CR and LF are refused; commands sent behind `STARTTLS` never run; `BDAT` chunks are never read as commands; signing in only after TLS; limits on connections (per address and in total), memory in flight, lines, sizes, recipients, errors and time; no way from a session that did not sign in to the sending queue; the sender's domain must belong to the tenant and be verified |
| **SMTP out** (delivery) | Downgrade, disclosure | A guard against stripped or injected `STARTTLS`; MTA-STS and DANE per mail host, enforced; TLS policies per domain; DKIM signing at delivery, and mail whose key cannot be read waits instead of leaving unsigned; the envelope sender is a signed token; a message that may have been delivered twice is marked |
| **Content of messages** (MIME, DKIM, SPF, DMARC, ARC, reports) | Overload, crashes | Limits on header bytes and count, nesting, parts, decoded size, parameters and addresses; parsers note what is irregular and go on; fuzzing (see [Fuzzing](#fuzzing)) |
| **IMAP** (mail apps) | Guessing passwords, overload, sending as others | Implicit TLS only; app passwords of members only, never dashboard passwords; one count of failed sign-ins for IMAP and SMTP together, per address and mailbox; limits on commands, literals, connections and memory; rights are checked again every 30 seconds; a mail app sends only from the addresses of its mailbox and within its daily limit |
| **HTTP out** (webhooks, MTA-STS, TLS reports, import, single sign-on, object storage) | SSRF | One client decides which addresses may be reached; a caller that follows somebody else's input gets public addresses only, checked after the name is resolved and for every connection; no redirects; no proxy; limits on size and time |
| **Credentials** | Guessing, theft | See [Credentials](#credentials) |
| **Secrets at rest** | Disclosure | DKIM keys, webhook secrets, TLS keys, the ACME account, relay passwords, bounce keys and passwords of imported accounts are sealed with AES-256-GCM, each bound to its key and its purpose; the ring of keys is protected with a certificate (`Secrets:KeyProtection=Certificate`) or a key kept outside the database (`Kms`); a ring that does not match the configuration stops the start; `None` is meant for development and logs a warning; the files of a move to another database hold no secret in the clear |
| **Storage** | Tampering, loss | An integrity check at the start and quarantine of a damaged SQLite file; tests that kill the process in every sync mode; every query names its tenant. Mail bodies in object storage are encrypted before they leave the server, so the provider sees sizes and times, not mail |
| **Dashboard and HTTP API** | XSS, CSRF, stolen sessions | A strict content security policy (no inline script or style, no `eval`), no sniffing, no framing, no referrer, HSTS over HTTPS; the session cookie is `HttpOnly` and `SameSite=Strict`, and every change needs the token of the session; few dependencies, exact versions, install scripts off |
| **Webmail** | Hostile mail runs in the browser, tracking | Message HTML is cleaned with DOMPurify and shown only in a frame without scripts and with a policy of its own; pictures of other servers load only after the reader asks; downloads are never shown by the browser |
| **Our screens inside a page of another product** | A foreign page reads mail with the session of its visitor | No page may, until the operator names it in `Api:EmbedOrigins`; then only `/mail/*` answers it, only to an access token, and a session cookie is taken off the request |
| **Mail API and access tokens** | Reading other people's mail | Only a person reaches mail: no API key, admin key or administrator does. An access token lives 15 minutes (one hour at most), opens mail and nothing else, and ends with its person's rights. A mailbox of others is answered like one that does not exist |
| **Admin keys** | One stolen key opens every tenant | Accepted from private networks only, never through a proxy, and on a port of their own when `Api:AdminKeyPort` is set; own scopes; never settings, certificates, routes, other keys or administrators |
| **Sign-in through another service** (OpenID Connect) | Forged tokens, swapped sign-ins, taking over an account by e-mail address | Code flow with PKCE; the signature of the token (public-key algorithms only), its issuer, audience, nonce and time, and the state of the browser are checked; with the provider of the server a person is matched by provider and subject only, and the link is written by an administrator or an admin key. With the provider of a company, a first sign-in may also match by an address the provider verified, but only a person of that company, only on its own verified domains, and only when the company allows it. The provider is reached with the SSRF guard, because a company types its address |
| **Second step and passkeys** | Guessing codes, replay, phishing, a stolen password | A password alone opens nothing when a second step is set up: the sign-in waits as a digest for ten minutes. A code works once, wrong codes count like wrong passwords, and recovery codes are kept as digests. A passkey answers one question of this site for this origin, with the person checked by the device; a counter that goes back is refused. A company can demand a second step, and `Api:RequireSecondFactorForAdmins` demands it of operators |
| **Administrators of a company, SCIM** | Too many rights, reach into another company | An administrator can have some rights only, and gives nobody rights they do not have; the last administrator with every right stays. A SCIM token is an API key with the scope `people` of one tenant: it never sees other tenants, mail or operators |
| **Company rules, quarantine, virus scanner** | Harmful files, mail that slips through when a scanner is down, people reading what is held | Decided while the sender waits. Without an answer from the scanner the sender is asked to come back. Dangerous files are found by their endings, also inside a ZIP, with limits on entries. Held mail is seen by administrators with the right `protection` and, where the company allows it, listed for the person it was sent to |
| **Audit log, legal hold, search across mailboxes** | Reading mail in secret, removing traces | Only the right `compliance` searches or exports, and every search, opened message and export is in the audit log with its words. The API cannot change or delete an entry. The operator of the server cannot search |
| **Calendars and contacts** (CalDAV, CardDAV) | Hostile XML and calendar files, other people's entries | Signed in with an app password of the person; document types and entities are refused; limits on size, elements, depth, lines and repetitions; an invitation changes an entry only when it comes from its organizer |
| **Browser notifications** | A push address that points inside, a push service that reads along | The address goes through the SSRF guard; the content is encrypted for the browser (RFC 8291) |
| **AI programs** (MCP, agent keys, OAuth) | Mail that gives orders to the program, too many rights, stolen tokens | See [AI programs](#ai-programs) |
| **Gateway and linked servers** | Taking over an address, sending advertising, reading held mail | See [Gateway](#gateway) |
| **HTTP-01 listener** (port 80) | Overload, disclosure | A small server of its own: it answers only `GET` and `HEAD` of a token an order waits for. Everything else is an empty refusal: 8 KiB of request head within 2 seconds, 5 seconds in total, 128 connections, 8 per client network. A made-up token costs at most one small read of the database per 50 ms. The answer is public by design (RFC 8555). The warnings that anybody can read name a kind of failure, never the words of the authority, an address or a certificate name |
| **Reverse proxy** | A visitor invents a client address | `X-Forwarded-For` counts only from the networks in `Dashboard:TrustedProxies`, which is empty by default; `/metrics` and admin keys refuse forwarded requests. For SMTP and IMAP the PROXY header is believed only from `Smtp:TrustedProxies` and `Imap:TrustedProxies`, and a connection from there without the header is refused |
| **Settings** | A misspelled setting switches a protection off without anybody noticing | A setting the server does not know, or a value it cannot use, stops the start; the message never repeats the value |
| **Release and supply chain** | Tampering | Protocol packages may use only a short list of libraries (checked by a test); exact versions at least seven days old, checked for licences and advisories; images and downloads are built only by GitHub Actions, with attestations and a list of their parts ([release.md](release.md)) |

### Credentials

- **Passwords** are stored as PBKDF2-SHA256 with 600,000 rounds and a salt each; an unknown user costs the same work. Only so many passwords are checked at once that one processor stays free for the mail (at least one is always checked). Further sign-ins wait for their turn, and the lock-out is looked at when the turn comes, so guesses sent all at once are counted too. API keys, admin keys, agent keys, app passwords and access tokens are random, and only a digest is stored; they are compared in constant time.
- **Failed sign-ins** are counted per address and per user over SMTP and the API together, and over all replicas on PostgreSQL, where the shared counts hold keyed digests instead of names. The check of the current password in `POST /me/password` uses the same count. A side effect: somebody with a stolen session who guesses there locks that user and address out for the rest of the 15-minute window. That is the price of not letting a session be used to guess the password.
- **Users** are managed by administrators and admin keys. Disabling, demoting, resetting or deleting a user ends their sessions in the same write, and a sign-in that was checked before such a change gets no session. The last enabled administrator cannot be removed. Generated passwords are shown once and never logged.
- **"Keep me signed in"** gives people who read mail a session of 30 days; administrators do not get it.
- **App passwords** open one mailbox in mail apps and nothing else. They end with the membership, the user or the tenant.

### AI programs

Mail is text written by strangers, and some of it is written for the program that reads it. No label or filter prevents that reliably, so the rights of the connection are the protection ([ai-agents.md](ai-agents.md)):

- Reading, drafting and sending are separate rights, given per connection and per mailbox. A connection never does more than its person may.
- Sending waits for the person's approval unless they chose otherwise, can be limited to known addresses, and has a daily limit that also counts what waits. A message that changed after the person saw it is not sent.
- There are no tools for deleting for good, for settings, members or passwords.
- The program gets the text a person would see: no hidden elements, no invisible characters, links written out, and the result of the sender checks beside it.
- OAuth 2.1 with PKCE; exact return addresses; refresh tokens change with each use, and an old one used again ends the connection. A web page of another site cannot call the tools.

What remains: a program with the right to send without approval can be talked into sending what it may read. The page where the right is given says so.

### Gateway

- A server is linked only after a person approved its code, which works for ten minutes and once. The secret is made by the server at home; the gateway stores its digest.
- An address goes to one server only.
- An address is always on a verified domain of the company, only an administrator of that company links a server, and every server has a daily limit.
- Held mail is encrypted in the gateway's storage, is given only to the server it belongs to, and is deleted once that server has stored it. The operator of the gateway sees who wrote to whom and when, and the server in memory sees the message while it checks it: **the operator of a gateway has to be trusted** like any mail provider.
- Mail that leaves carries no trace of the network address at home.

## Parser review checklist

1. Every length, count and nesting depth has a limit, and a test at the limit and above it.
2. Hostile input never stops the parser with a panic, never makes it reserve memory for a claimed (not actual) size, and never loops without consuming input.
3. Text from the network is made harmless before it reaches a log, a header, a bounce or a webhook (control characters, CR and LF).
4. Round trips, and comparisons with an independent implementation where one is available.
5. The parser has a target in `src/eggmail-fuzz-targets` that checks more than "no panic", with seeds in `fuzz/corpus`. Every finding is fixed, gets a unit test, and its input is kept in `fuzz/regressions/<target>/`.

## Fuzzing

Two layers use the same targets (`src/eggmail-fuzz-targets`). A test fails when a parser of hostile input has no target.

| Target | What it exercises | What it checks besides "no panic" |
|---|---|---|
| `smtp-protocol` | lines, commands, replies, `EHLO` capabilities, `DATA`, SASL PLAIN, xtext | a `DATA` stream read in one piece or in many gives the same bytes and the same end, so the smuggling defence does not depend on how TCP splits it |
| `smtp-session` | a real server on this machine (an open bounce listener and a submission listener) gets the bytes | the server closes the connection; every reply it sent is an SMTP reply |
| `mime` | headers, addresses, dates, encoded words, the tree of parts, content, checks, header edits, line endings | the limits; an edit leaves the body alone; no control characters in extracted text |
| `dkim` | the verifier over a whole message, and key records | number and state of the results |
| `spf` | records, macros, evaluation (the input is the record of every domain) | the lookup limits, the length of an expansion |
| `dns-message` | responses with every record type, names, queries | counts below what the header claims; a normalized name stays as it is |
| `dsn-arf` | bounces and complaints | the limit of recipients; no control characters in a field |
| `mta-sts` | policy files and records | the limit of patterns, the range of the age |
| `tls-rpt` | records and their addresses | one to eight addresses of a known kind |
| `auth-headers` | DMARC records, `Authentication-Results`, ARC chains | |
| `dmarc-aggregate` | reports in XML and gzip | |
| `verp` | bounce addresses, the first thing the server reads from a stranger's recipient | only tokens this server made are read, in one spelling, and not after their time |
| `dane` | TLSA records against real and hostile chains | a success rests on an unchanged record; no expired certificate and no other name passes |
| `eightbit-downgrade` | the conversion of a message for a server without 8BITMIME | seven-bit output, the same parts with the same content, a reason without control characters |
| `message-builder` | the builder behind `POST /send` | CRLF only, no line above 998 bytes, exactly the headers asked for; subject and sender read back |
| `smtp-client` | the client against a server that answers with the input | it always finishes, with a consistent result |
| `imap-command` | commands of mail apps, folder names in modified UTF-7 | the tag is the one that was sent; every folder name reads back |
| `imported-mail` | mbox files, saved messages, Gmail labels | a file read in parts gives the same messages; no bare line ending is left |
| `calendar` | iCalendar entries, repetitions, time zones, contact cards | what is written reads back as the same text; instances are in order and within the limit |
| `dav` | questions of calendar and contact programs | a document that is written reads back with the same elements |
| `office-file` | the ZIP and XML of Word, Excel, PowerPoint and OpenDocument files, read for the search | the same file gives the same text, and no more is unpacked than allowed |
| `passkey` | CBOR, authenticator data, public keys | no key accepts an empty signature; every part lies inside the input |
| `proxy-header` | both versions of the PROXY header | the client that was read is the one in the header |

**1. In every `cargo test`** (`cargo test -p eggmail-fuzz-targets` alone): the seeds, the corpus, every past finding, every beginning of every seed, and a fixed number of changed inputs per target with a constant seed.

**2. Guided by coverage** ([fuzz.yml](../.github/workflows/fuzz.yml), weekly and on demand): libFuzzer through `cargo-fuzz`, one job per target, 200 seconds each by default, starting from the corpus and the past findings, with a dictionary per target. An input that takes 30 seconds or 2 GiB of memory is a finding. A finding fails the run; its input is kept as an artifact for 30 days. The choice `selftest` runs a target with a planted defect, to prove that a finding does fail the run.

How to run a target, repeat a finding and add seeds is in [development.md](development.md#fuzzing).

**What fuzzing found so far.** All of it was found in the earlier .NET implementation, whose code the parsers here are ported from. Each input is kept in `fuzz/regressions`, and the Rust parsers have to handle it and give the answer recorded from the .NET parsers ([testing-offline-coverage.md](testing-offline-coverage.md#the-same-answers-as-the-earlier-server)). The runs of the Rust parsers found no defect in them so far; one run stopped at a mistake in the check itself (`eightbit-downgrade`, a part in base64 that calls itself a global message), and its input is kept too.

| Target | Finding |
|---|---|
| `tls-rpt` | A report address whose host is no valid international name stopped the parser |
| `dsn-arf` | Fields of a bounce were returned with control characters |
| `spf` | Shortening a name of thousands of one-letter labels copied it once per label: 78 MB for 16 KB of input |
| `verp` | A Kelvin sign in place of a `k` was read as the same token: a second spelling |
| `dane` | A key on an unknown curve stopped the check, so the next record was never tried and mail to that host waited |
| `eightbit-downgrade` | The reason for a failure carried the control characters of a media type |
| `message-builder` | A subject that looked like an encoded word was read as other text; a display name could carry control characters |
| `dmarc-aggregate` | Deeply nested XML took time that grew with the square of the depth; more than 32 levels are refused now |

## Inbound mail (the port-25 receive path)

Design: [design.md section 11](design.md#11-inbound-mail); decisions 95, 96, 103 and 124. The tests behind each point are in the [security test map](security-test-map.md#inbound-mail).

- **Open relay.** Three independent layers: the inbound listener takes a recipient only for a mailbox, or for a domain that receives mail and has a matching enabled route (everything else is refused at `RCPT`); nobody can sign in there; and the only way from a received message to the sending queue is a forward route that a signed-in tenant made, with its targets fixed in the route.
- **Backscatter.** Nothing is accepted and bounced. Every refusal is a reply in the conversation, and a message refused after `DATA` produces no message of any kind. Bounces to rewritten senders are checked and end here. Only the gateway returns held mail, and only to senders that SPF, DKIM or DMARC vouched for.
- **Smuggling and injection.** Bare LF or CR and NUL in `DATA` and in `BDAT` chunks close the connection, `LF.CRLF`, `CR.CRLF` and `CRLF.LF` never end a message, and plaintext behind `STARTTLS` never runs. Hostile values never reach a header as they are: the name of the client is checked, and reply texts made from a message are reduced to letters, digits, dots and hyphens.
- **Identity confusion.** The domains of `From` are collected the way a strict parser reads them and compared with every domain after an unquoted `@`. A field another reader would take for another address is *unusable* and recorded as `dmarc=permerror`, never as a pass.
- **Forged verdicts.** Every `Authentication-Results` that claims our name (or cannot be read) and every `X-EggMail-*` field except a genuine hop marker is removed before ours are added. A block of headers too large to read in full is refused.
- **Strangers and submission.** The port-25 listener has its own limit of connections (`Inbound:MaxConnections`), its own share of the memory for messages (`Inbound:MaxInFlightBytes`) and a share of that per client network (`Inbound:MaxInFlightBytesPerRemote`), so a flood of strangers cannot take what people need to send. An IPv6 client counts by its /64. A session ends after `Inbound:MaxSessionDuration`. A message to a bounce address from any sender but the null sender is limited to 1 MiB, and a report is read from its first 256 KiB. Lookups of `bounce.<name>` need a genuine token and are limited per client (10 a second) and in total (200).
- **Overload.** Messages per domain and per client in separate bounded tables, counted in one step, so messages that arrive together cannot all pass; a limit of recipients; the size checked at `MAIL`, at `RCPT` and while reading; checks with a time limit and a number of places, shared out per network, that answer `451` at once instead of queueing; at most 10 ARC sets and 3 `From` domains; limits of stored bytes per domain and tenant.
- **Several tenants.** One message may name recipients of several tenants. Each gets a copy of its own, all stored in one write. The `Received` header names a recipient only when there is exactly one.
- **The address of the client.** SPF, blocklists and the limits per client use the address of the connection. Behind a network that replaces addresses they mean nothing; [operations.md](operations.md) explains it, and the server warns once an hour.
- **Blocklists** are off by default, because every question tells the operator of the list who connects. Answers in `127.255.255.0/24` are errors, never hits, and a list that does not answer blocks nothing.
- **Guessing addresses.** Ten errors end a session. `550 5.1.1` does tell which addresses exist, as every mail server does; a route for every address removes the signal.
- **Loss and duplicates.** `250` is said only after the commit, one write covers all recipients, and actions are carried out at least once. A configuration that could not be read for 5 minutes is answered with `451`, never with "unknown address".
- **Reading.** A message is stored as it came. Received messages of a domain are shown only as text or as a download the browser never runs; text a stranger controls is made harmless before it is stored.
- **Keeping and erasing.** Retention per domain under the operator's ceiling; a waiting action is never deleted; deleting a domain with received mail needs `purgeInbound`; erasure by filter. Mail in mailboxes is the owner's and stays until they delete it.

**Spam and abuse.** The tests prove that the server cannot be *used* (as a relay, a reflector or a source of backscatter) and cannot be *overwhelmed* by one sender or tenant. They do not prove that it keeps spam out. The server records the results of SPF, DKIM, DMARC and ARC, acts on DMARC as the domain chose, can ask a blocklist, and can ask rspamd ([operations.md](operations.md)); without rspamd there is no filter for content. A filter that does not answer never stops mail. **Forwarding turns received spam into sent mail**: a tenant that forwards it spends the reputation of its domain and of the server's addresses. Limits, warm-up, suppression, rewritten senders and ARC limit and attribute that, and suspending the tenant stops it. The contact for abuse has to be an ordinary mailbox: `postmaster` and `abuse` at the *shared bounce domain* are accepted and dropped.

## Mailboxes

- Mail of a mailbox is shown to its members only. Administrators, API keys and admin keys see that a mailbox exists and how large it is, never a subject or a message; the message history leaves out subject and content, and the webhooks of the domain do not carry it. Adding a member is visible to the owner.
- `From` has to be an address of the mailbox, in the webmail, the API and mail apps alike. Each mailbox has a daily number of recipients.
- A message that failed DMARC where the domain asks for quarantine or rejection, and one without a usable `From`, goes to Spam unless the domain refuses it.
- An operator with access to the database *and* the keys can read mail. Encryption protects against a stolen database, backup or storage bucket, not against the operator.

## Inbound route actions

Received mail is attacker-controlled input that the server hands to customer systems. The route actions ([components/delivery.md](components/delivery.md#inbound-route-actions), design section 11.7):

* **SSRF.** An inbound webhook takes the same way as every event: the address actually connected to is checked (public ranges only, a changed DNS answer cannot swap it), the allowed networks of the tenant apply, and there are no redirects, no proxy, no cookies and no trace headers. A refused address is reported as `webhook_ssrf_blocked`.
* **Cross-tenant.** The route names an endpoint; the runner re-checks that the endpoint belongs to the message's tenant before sending and reads the route by tenant. Another tenant's receiver never gets a message even if a write path bug let the route through.
* **Injection.** The JSON payload is written by a JSON writer (everything escaped, so a hostile message cannot break the document). The `raw_mime` envelope and verdicts travel in `EggMail-*` headers as percent-encoded ASCII; a CR, LF or non-ASCII character in an address cannot add a header. Nothing from a message is placed in a URL, a header name or a log line (`actionLastError` holds codes only). Receivers must treat every field as attacker-controlled (documented in the API guide).
* **Secrets and leaks.** The webhook secret is opened only to sign; errors recorded for the tenant carry no URL, address or response body (the outbox attempt log keeps a snippet for outbound events; inbound deliberately does not, so a receiver cannot be used to read internal services through the failure text). Attachments are listed by path, never inlined and never with a pre-signed URL: a leaked payload does not leak the attachment.
* **Amplification and DoS.** One received message produces at most one webhook attempt stream (eight attempts over 27 h) per matching route (the first enabled route only); payloads are bounded (`Inbound:Webhook:MaxTextBytes`, 256 KiB of headers, 200 listed attachments, `MaxRawMessageBytes` for the raw format); the pool is bounded per replica and per tenant. **Tenant starvation** is closed in the claim itself: at most the per-tenant share of rows per call, and none for a tenant that already has attempts in flight on the replica, so a large backlog for a dead receiver does not delay other tenants; the per-domain rate limits and stored-bytes limits bound how fast a backlog can grow.
* **Failure notices.** A failed action is visible to the tenant (state, `inbound.action.failed`), never to the sender of the received mail.

## Inbound forwarding

* **Laundering a spoof.** A forward whose From is in the route's own organizational domain would carry an aligned SRS envelope and an aligned signature of the tenant's domain; a spoof of `ceo@tenant.com` would pass DMARC at the final receiver. The forwarder refuses such a message unless it passed DMARC when it was received (`unauthenticated_local_sender`). Messages from other domains get the unaligned route-domain signature only, which proves "this tenant's server handled it" and nothing about the From domain.
* **A From that names no clear identity is never forwarded** (decision 114). The check above reads the From leniently, so `ceo@tenant.com <x@evil.test>` looked like foreign mail of evil.test and was forwarded, while a reader of the copy (a mail client, Python's `email.policy`) sees the tenant's own address. The receive path already judges such a field unusable (design section 11.5) and stores `dmarc=permerror` for it; the forwarder refuses every message with that stored verdict (`unusable_from`, counted in `mta_inbound_forward_refused_total{reason}`), whatever domain it names, a message without a From included.
* **Signing.** The engine signs a forward with the key of the route's domain and never with the From domain; the original signatures are untouched (headers are added on top only). No key: unsigned, never signed with anything else.
* **Loops.** The target check at run time (route's domain, any inbound-enabled domain, the bounce domain), the signed hop marker (3 hops; forged markers count as zero; one marker only), the cap of 10 targets and the tenant's sending caps. The marker is dropped by a body-changing hop, which the `Received` limit of the receive path then bounds.
* **SRS.** An SRS address is accepted only from the null sender with a valid hash and age, then dropped (no relay, no backscatter, no open relay by forging); the hash is 40 bits and comparisons are constant time over every key of the ring; the local part never exceeds 64 octets whatever the original address.
* **A backlog of forwards is capped.** The copy of a forwarded message leaves the inbound store when it is queued, so the inbound quotas (stored bytes, rates) no longer see it, and the shared outbound queue keeps it for `Queue:MaxLifetime` when delivery stalls. Without a limit, anyone who can send mail to the domain could fill the queue at the inbound rate. `Inbound:Forward:MaxQueuedMessagesPerTenant` (5000), `MaxQueuedBytesPerTenant` (1 GiB) and `MaxQueuedMessagesPerDomain` (1000) are counted before every copy is queued; over a cap the forward waits on its ladder as `forward_backlog_full` and the message stays in the inbound store under its quotas.
* **The idempotency key cannot be squatted.** The forward of an inbound message is queued under the key `inbound:<id>` (30 days). A caller of the public API could have registered that key first (any 1 to 255 printable characters were accepted) and made the forward complete `done` with its body freed and nothing sent. The API now refuses keys that start with `inbound:` or `eggmail-`, and a forward whose key belongs to a message that is not a forward of this route fails with `forward_key_conflict` and keeps its body.
* **Forwards share the tenant's sending counters.** A forward is outbound mail of the tenant: it counts against the tenant's and the domain's hourly and daily caps and warm-up, so a flood of received mail that is forwarded can use up what the tenant needs for its own sending, and a copy that waits out the whole `Queue:MaxLifetime` expires with no notice to anyone (a forward never produces a bounce). The backlog caps above bound how much can wait; a separate counter scope for forwards is a follow-up ([open-questions.md](open-questions.md)).
* **A spoofed From with a passing SRS envelope is inherent to forwarding.** Mail from a foreign domain that failed that domain's DMARC at receipt is still forwarded: the copy carries our SRS envelope and the original signatures, and the final receiver's DMARC decision on the foreign domain is what protects the recipient. Only the route's own organizational domain is refused, because there our envelope and signature would make the spoof pass. Owner-level options, not built: confirming each forward target with its owner before the first copy (as Cloudflare Email Routing does), and forwarding only mail that did not hard-fail DMARC ([open-questions.md](open-questions.md)).
* **ARC on a hostile chain.** The chain a forward is sealed over is the sender's. Validation is bounded by the validator's own limits (10 sets, 25 key lookups) and by 5 seconds; a chain that is not validated in time is sealed over as `cv=fail`, so a runner slot is never held for longer. A newest seal that already says `cv=fail`, or a chain at the maximum, is not sealed over.
* **Targets come from the route only**, never from the message (`Reply-To`, `Bcc`, `Resent-*` are ignored).

## Inbound mail in the dashboard

Received mail is hostile content. The dashboard shows every field of a message (subject, addresses, header values, the text part) as text nodes of a framework that escapes them; the HTML part only in the sandboxed frame used for outbound mail (empty `sandbox`, `default-src 'none'` in its own CSP, remote images and styles blocked, so a tracking pixel does not report that the mail was read); the raw message and attachments are never opened, only saved (a Blob and a `download` attribute with a file name reduced to letters, digits and `. _ - ( )`). The e2e spec for hostile mail checks that nothing of a message becomes an element of the page, that no script of it runs, and that no CSP violation is reported. Deleting by filter needs a filter and the typed word; there is no button that empties a tenant.

## Operational guidance

- Run the container as the user it is built with (not root), with a read-only root file system and without capabilities, and publish only the ports you use. The files in `deploy/` do that.
- Use `Secrets:KeyProtection=Certificate` (a certificate that is not in the database) or `Kms` (a key from a mounted secret; see [operations.md](operations.md)). Keep backups of the database and the key apart: together they open every secret, alone neither does.
- Put the dashboard, the webmail and the API behind TLS (the built-in HTTPS listener serves the certificate of the server).
- Keep admin keys inside: `Api:AdminKeyPort` on a port only your own systems can reach.
- Give the storage bucket to one installation, and keep the bucket private.
- Look at the allowed networks of webhooks: internal addresses are refused unless an administrator opened them for a tenant.

## Known gaps

- **No external audit.** Recommended before production-critical use ([plan.md](plan.md)).
- Fuzzing guided by coverage runs weekly and on demand, minutes per target, not on every pull request. A clean run is evidence, not proof. A long campaign (hours per target) has not been done.
- Container hardening, image scans, `testssl.sh`, Internet.nl and the SMTP attack tools named in the design (smtpsmug, EAST, slowloris) have not been run against a deployed instance.
- ACME has not been verified against a real certificate authority.
- With several replicas, a hard sending limit can be exceeded by what the other replicas send in one 10-second interval, and the SMTP limit of connections per address holds per replica (decision 82). The limits per destination and the count of failed sign-ins are shared. While the database cannot be reached, each process counts failed sign-ins on its own.
