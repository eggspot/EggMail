# Accepting and delivering mail (`eggmail-delivery`, `eggmail-server`)

The delivery engine is `eggmail-delivery`. How mail gets in is in `eggmail-server`: `ingest` (SMTP), `submission` (the one path into the queue), `bounces` and `inbound`.

## Delivery

The engine leases due deliveries, groups them by message and recipient domain, and delivers the groups at the same time (`Delivery:Workers` and others in [operations.md](../operations.md)). A group is one SMTP transaction. For each group:

1. Expired deliveries and suppressed recipients end here; nothing is sent.
2. The message is read from the queue; without it the failure is permanent.
3. The DKIM key of the sending domain (or its nearest registered parent) is looked up, at most once a minute. Without a key the mail goes out unsigned; a key that cannot be *read* holds the mail for 5 minutes instead (decision 116).
4. Sending limits, then the destination's throttle ([policy.md](policy.md)). A refusal holds the mail without counting an attempt.
5. The envelope sender becomes a signed bounce address (not for bounces and forwards): at the sending domain's own return-path host once that is verified, otherwise at the shared bounce domain. The signature covers the recipient's domain, so a report that names an address elsewhere is ignored (decision 92).
6. The route: direct, or through a relay. Direct delivery tries the MX hosts in order, each with its own TLS decision ([tls.md](tls.md)). A connection or TLS failure moves on to the next host; once a server answers, its answer counts.
7. Each recipient's reply is classified: delivered, failed, or tried again later until the message expires.
8. The result is stored with its event, statistics and webhooks. For mail that came in by SMTP, a bounce message is queued *before* the failure is stored, under a key made from the deliveries it reports, so a crash in between does not send it twice.

A connection lost after the end of the message was sent is tried again and marked `possible_duplicate`; so is a delivery whose lease ran out while its holder was still sending (decision 83). Before a storage switch or a shutdown the engine stops claiming, waits, cancels what is left and gives the leases back; only deliveries whose end of data had begun are marked (decision R).

### Relays and TLS levels

Both lists are read again every 30 s, and at once after a change through the API of the same process. A change replaces the list as a whole; the next attempt uses it.

A relay's `tlsMode`: `none`; `starttls` (when offered, any certificate); `required` (certificate not checked); `verify` (trusted and for the relay's name); `implicit` (TLS from the first byte, checked). A kept connection is reused only for a target that asks for the same security, the same rule and the same login, so raising a policy is never bypassed by an idle connection. A relay that refuses the login is a temporary failure: it is the operator's configuration, not the recipient.

### Cancelling a queued message

`POST /messages/{id}/cancel` ends the *waiting* recipients of a message: the row goes, a `cancelled` event and webhook are written, and the message is freed with its last recipient. There is no bounce and no counter.

A delivery that is leased is being sent and is never touched: the cancel reports it as in flight (decision 86). The cancel takes rows in the same serialized step as a claim, so for every delivery exactly one of the two happened first. A row whose holder died or that is marked as a possible duplicate **may already have been sent**; cancelling it says so in the event and the webhook. A recipient that waits for its next attempt can always be cancelled.

### Metrics and traces

The queue gauges are read by a background loop (`Observability:QueueSampleSeconds`), never by a scrape. Each message is one trace: waiting time, and one span per delivery attempt. The trace id is the message id, so nothing is stored for it (decision 69). The metrics are listed in [operations.md](../operations.md#monitoring).

## 8-bit and internationalized mail

What is sent depends on what each server offers after EHLO:

| Message | Server | Result |
|---|---|---|
| 8-bit body | offers `8BITMIME` | sent as it is |
| 8-bit body | does not | converted to 7-bit ([mime.md](mime.md#8bitmime-downgrade)), **then** signed; without a safe conversion a permanent `5.6.1` |
| UTF-8 in the headers | offers `SMTPUTF8` | declared |
| UTF-8 in the headers | does not | permanent `5.6.9`; headers are not downgraded |
| sender with a non-ASCII local part | no `SMTPUTF8` | permanent `5.6.7`; with a bounce domain the sender is ASCII and this does not happen |
| recipient with a non-ASCII local part | no `SMTPUTF8` | the others are delivered; this one is offered to the remaining hosts and fails with `5.6.7` when all refuse |

- A domain is held in its ASCII form, so `user@bücher.example` needs no `SMTPUTF8`.
- A refusal of this kind is final only when every host of the domain was asked. If one could not be reached, the delivery is tried again.
- It is never sent through a relay instead: relays are for networks without port 25, not a way around a destination's limits.
- The recipient is not suppressed. Bounces for such mail follow RFC 6533.

## Accepting mail

**Submission.** SMTP submission and the API share one path: size and recipient limits, who may send ([policy.md](policy.md#who-may-send)), removal of `Bcc`, a missing Message-ID or Date added, content for the history when `History:Mode=Full`, durable storage. The message is parsed once. A mailbox's app password submits as that mailbox ([operations.md](../operations.md)). Unknown users cost the same time as wrong passwords, and failed logins are counted together with those of the dashboard and IMAP.

**Bounces.** The bounce listener takes only signed bounce addresses (and postmaster and abuse) and always answers `250` for them. A permanent failure that means "this recipient is gone" suppresses the address, a complaint suppresses it as a complaint; both go out as webhooks. With the history on, the report is attached to the message it is about, found by the signed address and the Message-ID.

**Inbound mail** for the domains tenants enabled is described in [design.md section 11](../design.md#11-inbound-mail) and [operations.md](../operations.md#inbound-mail).

## Inbound route actions

Design [section 11.7](../design.md#117-route-actions-executed-by-a-worker-after-the-250), decision 97. After the `250`, a worker carries out what the route says; delivery into a mailbox or to a linked server is part of the same table of routes.

* **Pool.** Up to `Inbound:Action:Concurrency` attempts per replica and `Inbound:Action:MaxConcurrencyPerTenant` per tenant, so one slow receiver never holds up other tenants. A claim counts the attempt and has a lease; a result from an older claim is refused.
* **One attempt** looks at the route as it is now: a route that became `store` or `discard` meanwhile completes with that note; a deleted route, a missing tenant or a missing body fails; a suspended tenant or inbound mail switched off waits.
* **Failures** are tried again on the retry schedule, then `inbound.action.failed` is published. `actionLastError` is a code, never an address or what the receiver answered.
* **Webhook.** The same signing, address checks and rules as other webhooks: no redirects, no proxy, no private addresses unless the tenant's allowlist has them. `410` disables the endpoint; the message keeps its remaining attempts. As `json` the text and HTML are cut at `Inbound:Webhook:MaxTextBytes` and attachments are listed with a path to fetch them; as `raw_mime` the body is the message itself and the verdicts are in `EggMail-*` headers. `webhook-id` is `evt_<id>`, with `-<n>` after the n-th manual retry.
* **Forward** (decision 98). The copy goes out from an SRS address at the route's domain, signed by that domain, with an ARC set that records what we checked. Its bytes are never converted, so the original signatures keep working, and it never causes a bounce message. Refused: targets this server receives for, a message that already went three rounds, a From in the route's own organization that did not pass DMARC, and a From the receive path could not use (decision 114). Waiting forwards are capped per tenant and domain.
