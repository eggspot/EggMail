# Delivery policy (`eggmail-policy`)

The rules the delivery engine and the intake ask: when to retry, what a reply means, how fast to send, which route, who may send. It does no I/O of its own except the two small jobs that share state (below). Time comes from the clock and jitter from a source that tests can replace.

**Every default below is a proposal of this project, not a standard,** and nothing has been tuned against real traffic. The deployment settings that change them are in [operations.md](../operations.md).

| Module | Decides | Reference |
|---|---|---|
| `retry_schedule`, `retry_after` | when to try again | decisions 18, 24 |
| `reply_classifier` | what a server's reply means | decision R |
| `destination_throttle` | how fast and how parallel per destination | design 3, 7.2 |
| `route_health` | which hosts and routes are down | design 7.2 |
| `route_planner` | direct, or through which relay | decision 18 |
| `replica_coordinator` | what replicas tell each other | decision 82 |
| `sending_limits`, `sending_counter_sync`, `warm_up` | caps and warm-up | design 2.4 |
| `sender_policy` | who may send from which address | design 8 |
| `verification_schedule` | when a domain's DNS is checked | design 8 |

## Retry schedule

| Rule | Default |
|---|---|
| Delays | 2 m, 5 m, 15 m, 30 m, 1 h, 2 h, 4 h, then every 4 h until the message expires |
| Jitter | plus or minus 10 % |
| Connection problem (no reply, 421, 4.4.x), first retry only | 1 m |
| Greylisting | 5 to 15 min |
| Throttling | twice the delay, at least 10 min, at most 8 h |
| Server hint ("try again in 20 minutes") | raises the delay to the hint (30 s to 4 h), never shortens it |
| Last attempt | when the next one would come after the expiry, one more 1 min before it if at least 2 min remain; otherwise the delivery expires now |

## What a reply means

The first digit decides between temporary and permanent; an enhanced code that contradicts it is ignored. Then specific RFC 3463 codes, then words in the text for generic codes, then general enhanced codes, then the reply code and the stage it came at. The first rule that matches wins, and its name is recorded.

| Class | Typical triggers | Address is suppressed |
|---|---|---|
| Delivered | 2xx | no |
| Temporary | other 4xx, 421, 4.4.x | no |
| Throttled | 4.7.x, 4.4.5, "rate limit", "too many connections" | no |
| Greylisted | "greylisted" with any 4xx | no |
| Recipient is gone | 5.1.1/2/3/4/6/10, 5.2.1, 5.2.4, "user unknown", 550/551/553 at RCPT without another signal | **yes** |
| Sender refused | 5.1.7/8, 5.7.20 to 24, 5.7.26/27, "SPF/DKIM/DMARC", any 5xx at MAIL FROM without another signal | no |
| Policy | other 5.7.x, blocklist words, "relay denied", 5.7.25 | no |
| Content | 5.6.x, "spam", "virus", any 5xx after DATA without another signal | no |
| Mailbox full | 4.2.2/5.2.2, "over quota", 552 at RCPT | no |
| Configuration | 5.3.x, 5.5.x, 5.7.8, 535, 5xx during EHLO or AUTH | no |

Only "recipient is gone" suppresses an address: a wrong suppression silently stops mail to a valid address, a missed one costs one more bounce. The word lists are written from memory of what Gmail, Microsoft, Yahoo, Postfix and Exim say, not from captured replies; other wording and other languages fall back to the stage rules.

## Throttling per destination

| Setting | Default |
|---|---|
| Ceiling | 20 connections, 600 messages a minute |
| Start | 5 connections, 120 messages a minute |
| Burst | 10 s of the current rate |
| Slow down | half, on a throttling reply or after 3 connection failures in 30 s; not below 1 connection and 6 messages a minute |
| Speed up | after 20 successes in a row: one connection and 10 % of the ceiling's rate |
| Quiet time after slowing down | 60 s |
| Forgotten | after 15 min without mail; at most 100,000 destinations are tracked |

Messages per connection are limited by the connection pool ([smtp.md](smtp.md#client), decision 117).

## Circuit breakers

Per route and per MX host: open after 5 connection failures in a row (failures older than 10 min do not count), for 5 min, doubling after each failed probe up to 1 h. Then exactly one probe is allowed; a success closes the circuit. A probe that never reports back frees its place after 2 min.

## Replicas

On PostgreSQL every replica runs a round each 5 s: it says it is alive, learns how many others are (seen in the last 20 s), divides the ceilings by that number, and exchanges what destinations told it. Connections are divided in whole numbers with at least one each, so a ceiling below the number of replicas is exceeded by their sum.

A slowdown one replica was told is applied once by the others, with the same rules, and not passed on. An open circuit is adopted only for MX hosts (never for a route), for at most 5 min, and not for a host this replica reached within the last 2 min, so one sick replica cannot stop the whole installation. A round that fails keeps the last share and sends its news next time. Sending mail touches memory only, never the database, for this.

SQLite is one process and has none of it.

## Relays

- Without a relay for the recipient's domain, mail goes direct. A relay lists the recipient domains it takes (a name, `*.suffix` or `*`) and optionally the sending domains it is for.
- A relay that names the sending domain is the **only** way out for that domain's mail to the recipients it takes: it never falls back to direct. This is how a server without a public address sends through its gateway.
- Otherwise direct comes first and the relays without sending domains follow by priority, then name.
- A connection that fails moves on to the next route. A temporary refusal waits. A permanent refusal is never tried on another route: a relay changes the sending address, SPF and alignment.
- Routes with an open circuit are left out while another one is left. Direct delivery is tried even then when nothing else is left: a few unreachable domains must not hold the mail for all others, and each unreachable host has its own circuit (decision 150). Mail that may only leave through its own relays waits until the first of them may be tried again.

## Sending limits and warm-up

Caps for the installation, per tenant and per sending domain, per UTC hour and day, unlimited until set. A check counts in every affected counter or in none, so parallel senders never exceed a cap. The answer is yes, "not before", or a refusal when the cap is zero or smaller than the batch.

Warm-up per sending domain: 50, 100, 200, 400, 800, 1,500, 3,000, 5,000, 10,000, 20,000 and 40,000 messages on the first days, then no warm-up cap; the stricter of warm-up and explicit cap applies.

Counting happens in memory. Every 10 s, at shutdown and before a storage switch, the difference since the last time is added to the stored counters, and the totals are read back, which is how a replica learns what the others sent. So a crash loses at most 10 s of counting, and a cap can be exceeded by what other replicas send in that time.

## Who may send

| Condition | Answer |
|---|---|
| Tenant disabled | `tenant_disabled` |
| Null sender | `null_sender_not_allowed` |
| Domain not registered to the tenant | `sender_domain_not_registered` |
| Not verified yet | `sender_domain_not_verified` |
| Verification failed | `sender_domain_verification_failed` |
| Sending paused | `sending_paused` |
| Verified, or records missing for a short while | allowed |

A refusal is `550 5.7.1` with a stable code for the API. The From domain and the envelope sender must both pass. Subdomains of a registered domain are allowed; a subdomain registered on its own has its own state. Names that only end alike (`notexample.com`) never match. Too many recipients are `452 4.5.3`, so clients split the message.

## Domain checks

| State | Checked |
|---|---|
| New | every 90 s for 15 min, every 15 min for a day, then hourly |
| Verified | daily; 15 min after a failed check |
| Records missing (2 failed checks) | hourly; still allowed to send for 72 h, then `Failed` and paused |
| Failed | daily; when the records return, it is verified and sends again |
| DNS did not answer | nothing changes; again in 5 min |
| "Check DNS" by hand | at least 30 s after the last check |

A pause set by hand is not lifted by a successful check.

## Known gaps

Nothing has been measured against real mail servers. Until a new replica is noticed (one round), the shares can add up to more than a ceiling.
