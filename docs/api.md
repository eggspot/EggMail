# HTTP API (v1)

The contract between the host and the dashboard (and API clients). Base path `/api/v1`. JSON in and out, UTF-8, timestamps are ISO 8601 UTC with milliseconds (`2026-10-12T08:00:00.000Z`), ids are lower-case 32-hex-digit UUIDv7 strings (no hyphens). The same endpoints behave identically on both storage backends (decision E); anything that depends on `History:Mode` says so and uses the error rules of [design.md §5.2](design.md#52-api-behavior-when-history-is-not-recorded-or-has-expired). Implementation notes are in [components/api.md](components/api.md).

Items marked **(addition)** were not in the first version of this document: response shapes the dashboard needs ([components/dashboard.md](components/dashboard.md), "API contract gaps") and behaviour the implementation had to decide.

Conventions: response members are camelCase except where listed as snake_case (`next_cursor`, `request_id`, `event_types`, `content_type`, `content_id`, `reply_to`, `store_attachments`, `history_mode`, `expired_at`, `retention_days`). Optional members that have no value are omitted; members typed `... | null` are written as `null`. Unknown members in a response must be ignored by clients. Lists are either a bare array (domains, webhooks, keys, credentials, tenants, certificates, events, attempts, recent events) or `{ "items": [...], "next_cursor": "..." | null }` (messages, suppressions); `next_cursor` is opaque.

## Authentication

- **API clients:** `Authorization: Bearer <api key>` (`egm_<8 character id>_<43 character secret>`). Keys are shown once at creation, stored as SHA-256 digests, scoped to one tenant and to a list of scopes (`send`, `read`, `domains`, `webhooks`, `suppressions`, `keys`, **(addition, decision 95)** `inbound:read` and `inbound:write`, **(addition, decision 124)** `mailboxes`, and **(addition, decision 157)** `people`, `protection` and `compliance`). A key of a suspended tenant is refused (`403 tenant_disabled`). A key never reaches `/admin/*`, and naming another tenant in `X-Tenant-Id` is `403 forbidden`.
- **Platforms that embed the server (addition, decision 120):** `Authorization: Bearer <admin key>` (`egma_...`), made by an administrator under [Admin keys](#admin-keys-role-admin-addition). An admin key serves every tenant, with the scopes it was given: `tenants` (`/admin/tenants*`), `users` (`/admin/users*`, never an administrator's account), `usage` (`/admin/usage*`), and any scope of a tenant key, used with `X-Tenant-Id` like an administrator (it also works on a suspended tenant). It never reaches the rest of `/admin/*` or `PUT /settings`. It is accepted only from `Api:AdminKeyAllowedNetworks` (loopback and private networks by default), only without `X-Forwarded-For` or `Forwarded`, and only on `Api:AdminKeyPort` when that is set; anywhere else the answer is `403 forbidden`, whether the key exists or not.
- **Access tokens (addition, decision 126):** `Authorization: Bearer <access token>` (`egmt_...`) stands for one person and opens only [`/mail/*`](#mail-addition). A platform makes one for a person of its own app under [Dashboard users](#dashboard-users-role-admin-addition), so the app reads that person's mail without a password or a cookie. It ends after 1 to 60 minutes, when it is revoked, or with the account; elsewhere it is `403 forbidden`.
- **AI connections (addition, decision 131):** an agent key (`egmk_...`) or an access token from the OAuth sign-in (`egmo_...`) opens only `/mcp`, within what the person allowed. See [AI access](#ai-access-addition).
- **Linked servers (addition, decision 133):** the secret of a server without a public address (`egml_...`) opens only [`/gateway/*`](#linked-servers-addition), for that server.
- **Dashboard:** `POST /api/v1/session` with `{ "user": "...", "password": "...", "remember"? }` sets an HttpOnly, `SameSite=Strict` cookie `eggmail_session` (`Secure` unless the request is plain HTTP from a loopback peer; `Api:CookieSecure`) and returns `{ user, role, tenantId }`. The cookie holds a random secret; the server keeps only its SHA-256 digest and the session (absolute lifetime 12 h, ended after 2 h without use; `Api:SessionLifetime` and `Api:SessionIdleTimeout`). Mutating requests (`POST`, `PUT`, `PATCH`, `DELETE`) with a cookie must carry the `X-CSRF-Token` header returned by `GET /api/v1/me` as `csrfToken`, otherwise `403 forbidden`. Bearer requests need no CSRF token. With `remember: true` (**addition**) the browser keeps the cookie and the session lasts `Api:RememberedSessionLifetime` (30 days), used or not; for an administrator it changes nothing. A new sign-in replaces the session of the cookie it presents. **(addition)** `DELETE /api/v1/session` signs out (idempotent: `204` even without a session; with a live session it needs the CSRF token).
- **Another service (addition, decision 121):** when the operator set up `Oidc:*`, a browser that opens `GET /api/v1/session/oidc?returnTo=/mail/` is sent to that service and comes back signed in (`302` each time, with the same `eggmail_session` cookie as above). `returnTo` is the path of a page of this server, default `/`; anything else is `400 validation_failed`. `remember=true` keeps the person signed in as above. The service returns to `GET /api/v1/session/oidc/callback`, an address on `Dashboard:PublicUrl` that has to be registered there. A sign-in that fails ends on the asked page with `signInError` in the query: `expired` (started in another browser, or more than 10 minutes ago), `declined`, `refused` (the service or its token was not accepted), `unavailable`, `too_many_attempts`, `not_linked` (nobody here is linked to that account) or `disabled`. People are matched only by the id the service gives them, set under [Dashboard users](#dashboard-users-role-admin-addition), never by email address. Without `Oidc:Issuer` the first is `404`, unless it names a company with a service of its own.
- **Second step (addition, decision 158):** when the person has set one up, `POST /session` answers `202` with `{ "secondStep": { "kinds": ["authenticator_app" | "passkey"], "passkey": { "challenge", "siteId", "credentials" } | null } }` and a cookie that opens nothing yet. `POST /session/second-step` with one of `{ "code" }`, `{ "recoveryCode" }` or `{ "passkey": { "credential", "clientData", "authenticatorData", "signature" } }` finishes the sign-in within 10 minutes; a wrong answer is `401` with `reason: "wrong_code"` and counts as a failed login. A code works once. `POST /session/passkey/start` → `{ challenge, siteId, credentials: [] }` and `POST /session/passkey` `{ "passkey", "remember"? }` sign in with a passkey alone. Binary values are base64url without padding. Passkeys need `Dashboard:PublicUrl` (`409`, `reason: "no_public_url"`).
- **Sign-in service of a company (addition, decision 159):** `GET /session/company?address=anna@example.com` → `{ "name" }`, or `404` when the company signs in with passwords. The browser then goes to `GET /session/oidc?company=<address>&returnTo=`, which works like the sign-in above with the service of that company. When the company allows nothing else, `POST /session` is `403` with `reason: "company_sign_in_required"`.
- **Your own account (addition, decision 158):** `GET /me/second-factors` → `{ items: [{ id, kind, name, createdAt, lastUsedAt }], recoveryCodesLeft, hasPasskeys, needsPassword }`. `POST /me/second-factors/authenticator-app/start` → `{ secret, address }` (`address` is an `otpauth://` link for a QR code), then `POST /me/second-factors/authenticator-app` `{ "secret", "code", "name"?, "password"? }`. `POST /me/second-factors/passkey/start` → `{ token, challenge, siteId, userId, userName, algorithms, knownCredentials }`, then `POST /me/second-factors/passkey` `{ "token", "clientData", "attestation", "name"?, "password"? }`. Both answer `201` with `{ factor, recoveryCodes }`; the ten recovery codes come with the first one only and are shown once. `DELETE /me/second-factors/{id}` and `POST /me/recovery-codes` (new codes, the old ones stop working) take `{ "password" }` too. The password is needed when `needsPassword` is true. `GET /me/sessions` → `{ items: [{ id, isThisOne, address, program, signedInBy, createdAt, lastSeenAt, expiresAt }] }`; `DELETE /me/sessions/{id}` ends one, `DELETE /me/sessions` every other one.
- **Roles:** `admin` (all tenants; selects the tenant for tenant endpoints with the `X-Tenant-Id` header: missing is `400 validation_failed` with field `X-Tenant-Id`, unknown is `404`) and `tenant` (one tenant; a different `X-Tenant-Id` is `403`). **(addition, decision 121)** `member` (one tenant) reads and writes the mailboxes shared with them and reaches no endpoint of the tenant. `/admin/*` needs the admin role, or an admin key with the scope named above.
- **Accounts** are created and managed through the API (see "Dashboard users" below), besides `mta admin create` and the bootstrap administrator; a user changes their own password with `POST /me/password`.
- `GET /api/v1/me` returns `{ user, userId, role, tenantId, tenantName, csrfToken, authenticatedBy: "session" | "api_key", scopes?, mustChangePassword }` (**addition**; `csrfToken` and `userId` are null for API keys; `role` is `admin_key` for an admin key). **(addition)** `mustChangePassword` is true for a session of a user whose password is a temporary one (the generated password of the first administrator): `scopes` of a person is there when they are an administrator with only some rights (see [People](#people-people-scope)), and `mustSetUpSecondFactor` is true when the company or `Api:RequireSecondFactorForAdmins` asks for a second step the person does not have yet: until then only the endpoints of the own account answer. `hasPassword` is false after a sign-in with another service, and `isCompanyAdmin` is true for an administrator with every right. Until the password is changed with `POST /me/password` every request of that session except `GET /me`, `POST /me/password` and `DELETE /session` is `403 password_change_required`.
- Failed logins are rate limited per client address and per user name (10 failures in 15 minutes lock that address or user for the rest of the window: `429 rate_limited` with `Retry-After`; user names are normalized like the lookup, so padding or case does not give a new budget, and a successful sign-in clears only that user's count, never the address's) and share the counters with SMTP AUTH, so an attacker does not get a fresh budget per port. Unknown users and wrong passwords answer identically (and cost the same time).
- **Tenant isolation:** every query is keyed by the tenant the request resolved to. A resource of another tenant is indistinguishable from one that does not exist (`404`), for every verb.

## Errors

RFC 9457 problem details (`application/problem+json`): `{ "type", "title", "status", "detail", "code", "request_id", ... }`. `type` is `https://eggmail.example/problems/<code>` (a placeholder, no domain is registered). `request_id` (`req_` + 16 hex digits) is also sent as `X-Request-Id` on every response. Responses are `Cache-Control: no-store`. Stable `code` values:

| code | status | meaning |
|---|---|---|
| `unauthorized` | 401 | missing, malformed, unknown or revoked credentials, or an ended session (`WWW-Authenticate: Bearer`) |
| `forbidden` | 403 | wrong role or scope, missing/invalid CSRF token, wrong `X-Tenant-Id` |
| `not_found` | 404 | unknown resource or path |
| `validation_failed` | 400 | `errors: [{field, message}]`; field names are request member names, `name[i]` for array elements, `a.b` for nested members, or a header/query name; unknown request members, malformed JSON and wrong types are reported the same way |
| `rate_limited` | 429 | with `Retry-After` (seconds): failed logins, "Check DNS" (`POST /domains/{id}/verify`), a busy server |
| `domain_not_verified` | 403 | the From domain is not registered to the tenant, is pending/failed, or sending is paused; `reason` carries the specific cause (`sender_domain_not_registered`, `sender_domain_not_verified`, `sender_domain_verification_failed`, `sending_paused`) |
| `recipient_suppressed` | | reserved; suppressed recipients are accepted and recorded as `suppressed` |
| `payload_too_large` | 413 | request body or message over the limit |
| `idempotency_conflict` | 409 | the `Idempotency-Key` was used with a different request |
| `history_not_recorded` | 410 | `History:Mode=StatsOnly` (with `history_mode: "StatsOnly"`) |
| `body_expired` | 410 | content past `Content:RetentionDays` (with `expired_at`, `retention_days`) |
| `message_not_found` | 404 | unknown id, or older than `Retention:MetadataDays` |
| `attachments_not_stored` | 409 | resend of a message whose attachments were not kept |
| `not_ready` | 503 | the storage, the switch engine or ACME is not available; `Retry-After: 5` |
| `conflict` | 409 | **(addition)** the request conflicts with the current state (rotation in progress, switch step in the wrong state, duplicate upload, `reason: "last_admin"` when the change would remove the last enabled administrator, ...) |
| `query_too_slow` | 503 | **(addition)** a message search or statistics query ran past the database's statement timeout (`Storage:Postgres:ReadOnlyStatementTimeoutSeconds` on the read-only role); no `Retry-After`: narrow the query (shorter time range, more filters) |
| `tenant_disabled` | 403 | **(addition)** the tenant is suspended |
| `password_change_required` | 403 | **(addition)** the person signed in with a temporary password (not through a sign-in service); only `GET /me`, `POST /me/password` and `DELETE /session` are allowed |
| `content_not_recorded` | 410 | **(addition)** the content of the message was never recorded (`Content:Mode=None`) |
| `unsupported_media_type` | 415 | **(addition)** the body is not `application/json` |
| `inbound_body_gone` | 410 | **(addition, decision 95)** the received message has no stored body any more (discarded, a completed forward, expired) |
| `server_error` | 500 | **(addition)** unexpected failure; the detail is generic and the cause is only in the server log, quote `request_id` |

Request bodies are limited (JSON: 1 MiB `Api:MaxBodyBytes`, the two sending endpoints 40 MiB `Api:MaxSendBodyBytes`) and checked while streaming, so an oversized chunked body is also refused.

## Capabilities

`GET /api/v1/capabilities` (no auth needed for the dashboard shell to adapt; cached for a few seconds) returns:

```json
{ "version": "0.1.0", "backend": "sqlite", "history": { "mode": "full" }, "content": { "retentionDays": 7, "storeAttachments": false },
  "limits": { "maxMessageBytes": 26214400, "maxRecipients": 50 }, "inbound": { "enabled": false }, "externalSignIn": { "provider": "oidc", "displayName": "Acme ID" } | null,
  "mailImport": { "sources": ["imap", "microsoft", "file"], "partBytes": 26279936 } | null, "aiAccess": { "url": "https://mail.example.com/mcp", "allowsRegistration": true } | null,
  "linkedServers": true | false, "warnings": [ { "code": "sqlite_sync_off", "message": "..." } ] }
```

`inbound.enabled` is the master switch `Inbound:Enabled` (the server receives mail; the dashboard shows or hides its inbound pages by it). `mailImport` says what old mail can be [imported](#importing-mail) from, and is `null` when that is switched off. `aiAccess` tells where AI tools connect ([AI access](#ai-access-addition)); its `url` is `null` without `Dashboard:PublicUrl` (then only agent keys work), and the whole member is `null` when AI access is switched off. `linkedServers` is there when this server is a gateway for [servers without a public address](#linked-servers-addition). `backend` is `sqlite`, `postgres` (or `memory` in tests). `history.mode` is `full` or `statsonly`. `content.storeAttachments` is the global default and only true when the master switch `Content:AllowAttachmentStorage` is on. The dashboard hides per-message pages only when `history.mode` is `statsonly`, never based on `backend`. `warnings` drives the persistent banner (decision P); `sqlite_sync_off` is shown on every page while it is present. Codes in use: `sqlite_sync_off`, `queue_persistence_memory`, `self_signed_certificate` (only a first-run certificate is active), `certificate_expiring` (14 days), `certificate_expired`, `acme_pending` (ACME is configured and the first certificate has not been issued yet) and `acme_failing` (an ACME order or renewal is failing; the message carries the failure count, a category of the failure (never the error text: the full `lastError` is in `GET /admin/certificates/acme`), the next attempt and what keeps serving; decision 87).

## Sending

`POST /api/v1/messages` (scope `send`), optional `Idempotency-Key` header (1 to 255 printable ASCII characters):

```json
{ "from": "Name <sender@example.com>", "to": ["a@x.test"], "cc": [], "bcc": [], "reply_to": "r@example.com",
  "subject": "Hello", "text": "plain", "html": "<p>html</p>",
  "headers": { "X-Campaign": "autumn" },
  "attachments": [ { "filename": "a.pdf", "content_type": "application/pdf", "content": "<base64>", "content_id": null } ],
  "store_attachments": false, "tags": ["welcome"], "one_click_unsubscribe": false }
```

With `one_click_unsubscribe` the server adds `List-Unsubscribe` and `List-Unsubscribe-Post` headers (RFC 8058) with a link of its own, as Gmail and Yahoo ask of bulk senders, and puts who follows it on the [suppression list](#suppressions-suppressions-scope) with the reason `unsubscribe`. It needs exactly one recipient and `Dashboard:PublicUrl`. Mail people write themselves still reaches such a recipient.

Response `202`: `{ "id": "<message id>", "status": "queued", "recipients": 1 }` (`recipients` counts distinct addresses). `subject` and at least one of `text`/`html` are required. Validation: the From domain must belong to the tenant and be `verified` (or `temporary_failure`; a subdomain of a registered domain is fine unless it is registered itself), at most 50 recipients in total (`to` + `cc` + `bcc`, `Smtp:MaxRecipients`), total size within `maxMessageBytes` (`413 payload_too_large`), no CR, LF, NUL or other control character (tab is allowed) in the subject, display names or headers (rejected, never sanitized), custom headers must not be ones the server owns (`From`, `Sender`, `To`, `Cc`, `Bcc`, `Reply-To`, `Subject`, `Date`, `Message-ID`, MIME and content headers, `Received`, `Return-Path`, `DKIM-Signature`, `Authentication-Results`, ARC, `Resent-*`, `In-Reply-To`, `References`, `X-Mta-*`), attachments are base64, a `content_id` makes the attachment an inline resource. `Bcc` recipients get the message but the header is never written. International addresses are composed with UTF-8 headers and queued as SMTPUTF8. Suppressed recipients are accepted into the response but recorded as `suppressed` when delivery is attempted. `store_attachments` follows the precedence per-send flag, then the tenant setting `Content:StoreAttachments`, then the global default, behind the master switch `Content:AllowAttachmentStorage`. **(addition)** `tags` are validated (at most 10, 1 to 64 characters without control characters; a repeated tag is kept once) and stored with the message's history (`History:Mode=full`; under `statsonly` nothing is stored per message). They are returned by the messages API below and can be searched with `tag`. `/messages/raw` takes no tags.

`Idempotency-Key` (per tenant, remembered 24 h; keys that start with `inbound:`, `eggmail-` or `mailbox:`, in any case, are reserved for the server and answered `400 validation_failed`): the same key with the same body returns the original result (`202` with the original id, header `Idempotent-Replayed: true`, nothing new is queued); the same key with a different body (compared by SHA-256 of the request bytes, and the endpoint) is `409 idempotency_conflict` and nothing is queued. A request that is refused (validation, unverified domain) does not use up the key.

`POST /api/v1/messages/raw` accepts `{ "from", "to": [...], "raw": "<base64 RFC 5322 message>", "store_attachments"? }` for pre-built (for example already DKIM-signed) mail; bare LF line endings are normalized to CRLF; the message must have exactly one `From` header, of a verified domain of the tenant, exactly as for composed mail, and at most 1,000 headers of 256 KiB in all. Both endpoints go through the same submission service as SMTP, so limits and sender policy are identical. The number of send bodies held in memory at once is bounded (`429 rate_limited` when the server is busy).

## Messages (`read` scope; per-message history, `History:Mode=full`)

- `GET /messages?recipient=&sender=&subject=&status=&tag=&from=&to=&limit=&cursor=` → `{ items: [MessageSummary], next_cursor }`, newest first, `limit` 1 to 200 (default 50). `recipient` and `sender` match exactly (case-insensitive), `subject` is a substring, **(addition)** `tag` matches one whole tag exactly (case-sensitive, at most 64 characters), `from`/`to` are `[from, to)` timestamps. **(addition)** `MessageSummary` = `{ id, receivedAt, subject, from, recipients: [..], recipientCount, status, size, tags: [..] }` (`tags` is empty for a message sent without tags); `from` is the envelope sender; `recipients` holds at most 5 addresses (with `recipientCount` for the rest) and is empty when the storage provider cannot list them cheaply.
- `GET /messages/{id}` → `{ id, tenantId, receivedAt, subject, from, recipients: [..], recipientCount, status, size, tags: [..], content: { state: "available"|"body_expired"|"not_recorded", text?, html?, attachments: [{ filename, content_type, size, content_id }], truncated }, rawRetained }`. `status` is one of `queued`, `delivered`, `deferred`, `partial`, `bounced`, `expired`, `suppressed`, `cancelled`, `complained` and is the aggregate over recipients. **(addition)** A bounce or complaint that arrives after the remote server accepted the message (an asynchronous report to the bounce address) is attached to the message: a `bounced` or `complained` event appears in `/events` (with the reported recipient, enhanced code and diagnostic) and a `delivered` message becomes `bounced` (`partial` when it had several recipients) or `complained`. The message is found by the `Message-ID` in the returned headers within the tenant named by the signed bounce address, so a bounce that does not quote it (or quotes a message this server did not send) is only suppressed and published as a webhook. Nothing is attached under `statsonly`.
- `GET /messages/{id}/events` → `[ { id, type, at, recipient, smtpCode, enhancedCode, message, mxHost, route, tls } ]` (types: `queued`, `delivered`, `deferred`, `bounced`, `expired`, `suppressed`, `cancelled`, `complained`, `aborted_by_switch`, `possible_duplicate`; **(addition)** `bounced` and `complained` can also come from an asynchronous report, without a delivery attempt behind them). **(addition)** `tls` is `null` or `{ used, version?, cipher?, verified, policy?, peerSubject?, peerIssuer?, peerSha256?, policyErrors?, startTlsAdvertised, plaintextFallback }`.
- `GET /messages/{id}/content` → `{ state, text?, html?, attachments, truncated }`; `410 body_expired` once past `Content:RetentionDays`; **(addition)** `410 content_not_recorded` when content was never recorded.
- `POST /messages/{id}/resend` → `202` `{ id, recomposed }` with the new message id; from retained raw (`recomposed: false`), or re-composed from the stored text/html for attachment-free messages (`recomposed: true`; headers are not byte-identical, the From display name is lost and only a single recipient appears in `To`, so Bcc'd recipients are never revealed); `409 attachments_not_stored`; `410 body_expired`; **(addition)** `409 conflict` when the stored content was truncated or the message has no sender. **(addition)** Resending needs the `send` scope (it sends mail), not `read`; the sender policy runs again.
- `POST /messages/{id}/cancel` (scope `send`, like resend, because it decides what is sent) stops delivery to the recipients of a message that are still **waiting** (queued, or deferred until their next retry). **(addition, decision 86)** Optional body `{ "recipients": ["a@x.test"] }` (1 to 200 addresses; each is compared with the recipient as a whole address, ignoring case); without a body, or `{}`, every waiting recipient is cancelled. An empty list is `400 validation_failed` (never "all"), as is an invalid address (`recipients[i]`) or an unknown member. Response `200`: `{ id, status?, cancelled: [..], inFlight: [..], transferHeld: [..], notWaiting: [..] }`: `cancelled` are the recipients finished as `cancelled` (sorted); `inFlight` the waiting recipients that a delivery attempt holds at this moment and that were therefore left alone (they finish normally: delivered, deferred or bounced); `transferHeld` the waiting recipients that a storage backend switch holds (left alone until the switch is finished or rolled back); `notWaiting` the *named* recipients that were not waiting (already delivered, bounced, expired, suppressed or cancelled, or not a recipient of the message; always empty when no names were given); and `status`, the message status afterwards, present when history is recorded. If nothing could be cancelled the answer is `409 conflict` (`inFlight`, `transferHeld` and `notWaiting` as problem extensions, same names as in the `200` body) whose detail says which case it is: everything waiting is being delivered right now (try again when the attempt has ended), a backend switch holds it, or nothing named is waiting. A repeated request whose work is already done is `200` with `cancelled: []`: every named recipient already has a `cancelled` event, or (without names) the message is `cancelled`. Cancelling needs no history and works under `History:Mode=statsonly` as well (no `status` is returned there; a message with nothing waiting cannot be told from an unknown one, so it is `404`); otherwise an unknown id, another tenant's message and a message older than `Retention:MetadataDays` with nothing waiting are `404 message_not_found`. Each cancelled recipient gets a `cancelled` event (`History:Mode=full`; its `message` is "Cancelled before delivery."), and a cancelled recipient is never attempted or retried again; the message status follows the usual rule over the final recipients (all cancelled is `cancelled`; a delivered recipient makes it `partial`, a bounced one `bounced`). A recipient whose earlier attempt may already have sent the message (its lease ran out without a report, or it is flagged `possible_duplicate`) is cancelled too, with a `possible_duplicate` event and the text "Cancelled while the outcome of an earlier delivery attempt was unknown; the message may already have been sent.". A cancel sends **no bounce message** to the sender and counts in **no statistic** (accepted stays accepted; the recent-events ring records `cancelled`); it publishes a **`message.cancelled` webhook event** per cancelled recipient to the tenant's subscribed endpoints (see Webhooks). Cancelling is not undoable; sending again is `POST /messages/{id}/resend`. Only deliveries that nothing holds are touched: a delivery is leased from the moment the engine takes it until its result is recorded, so a cancel never races a transmission (see [components/delivery.md](components/delivery.md#cancelling-a-queued-message)).
- Under `History:Mode=statsonly` all of the above except cancel return `410 history_not_recorded`.

## Domains (`domains` scope)

- `GET /domains`, `POST /domains` `{ "name": "mail.example.com" }` (`201`; creates an RSA-2048 DKIM key whose private half is stored protected, and returns the records), `GET /domains/{id}`, `DELETE /domains/{id}` (`204`; **`409 conflict`, `reason: "inbound_messages_exist"`, `messages: <n>` (the count only for a key that also holds `inbound:read`; how much mail there is is information about the mailbox), while the domain still has received mail, unless `?purgeInbound=true` is given**, which first switches receiving off for the domain, then deletes the received messages and their bodies in batches, then deletes the domain, and needs `inbound:write` as well as `domains`; **a domain that still has mailboxes** is refused the same way with `reason: "mailboxes_exist"`, unless `?purgeMailboxes=true` is given, which deletes them with their mail and needs `mailboxes` as well). Names are normalized (lower case, A-labels, no trailing dot); a name must be a host name with at least two labels (no IP addresses, no underscore); a registered name (by any tenant) is `400 validation_failed` on `name`; at most 200 domains per tenant (`Api:MaxDomainsPerTenant`).
- Domain object: `{ id, name, status: "pending"|"verifying"|"verified"|"temporary_failure"|"failed", sendingPaused, readyToSend, createdAt, lastCheckedAt, nextCheckAt, lastError, returnPathVerified, records: [ { type, host, value, ttl, purpose, status, found?, expected, required, note } ], dkim: { selector, publicKey, active, createdAt, retiredAt }, dkimKeys: [..] }`. `readyToSend` is the single answer to "can mail be sent from this domain now": the status is `verified` (or `temporary_failure`, which keeps sending) and sending is not paused. **(addition)** `createdAt`, `returnPathVerified`, `records[].required` (only required records decide verification; everything else is advice) and `dkimKeys` (every key, oldest first); `dkim` describes the newest key, and `active: false` means it does not sign yet (see rotation). `records[].status` and `found` come from the last check of the domain, stored per record, so a restart or another replica shows the same result; a DNS outage during a check keeps the previous result of the records it could not look up. Only a domain that has never been checked since results were stored (a verified domain from before schema version 4) shows its required records as `ok` and the rest as `pending` until its next check. Checks and key rotations of one domain are serialized across all replicas by a lease in the config store (`Verify now` answers `429` and a rotation `409` while another replica holds it; a replica that dies mid-check frees the domain after five minutes).
- **(addition) Records of a domain** (`records[].purpose`, in this order; `value` is exactly what to publish, `expected` repeats it next to `found`, `note` says what the record is for):

  | `purpose` | `type` and `host` | `value` | `required` |
  |---|---|---|---|
  | `dkim` | `TXT` `<selector>._domainkey.<domain>` (one per published key; only the signing key is required) | `v=DKIM1; k=rsa; p=<key>` | yes |
  | `dkim_ed25519` | `TXT` `<selector>-ed._domainkey.<domain>` (one per published key) | `v=DKIM1; k=ed25519; p=<key>` | no |
  | `return_path` | `CNAME` `bounce.<domain>` (only when `Delivery:BounceDomain` is set) | the bounce domain | yes |
  | `spf` | `TXT` `<domain>` | `v=spf1` plus `include:<Api:SpfInclude>`, `ip4:`/`ip6:<Delivery:PublicSendingIp>`, else `a:<Hostname>`, then `~all`; **no SPF record is listed when there is nothing to authorize** | no |
  | `dmarc` | `TXT` `_dmarc.<domain>` | `v=DMARC1; p=<Domains:DmarcPolicy>; rua=mailto:<Domains:DmarcReportAddress>` | no |
  | `tls_rpt` | `TXT` `_smtp._tls.<domain>` (only when `Domains:MtaStsMode` is not `Off`: it concerns mail the domain receives) | `v=TLSRPTv1; rua=mailto:<Domains:TlsReportAddress>` | no |
  | `mta_sts` | `TXT` `_mta-sts.<domain>` (only when `Domains:MtaStsMode` is not `Off`) | `v=STSv1; id=<hash of the policy file>` | no |
  | `mta_sts_host` | `CNAME` `mta-sts.<domain>` (same condition) | `Hostname`: the name that must point at this server | no |
  | `bounce_mx` | `MX` `<Delivery:BounceDomain>` (when `Hostname` is a fully qualified name) | `10 <Hostname>` | no |
  | `inbound_mx` | `MX` `<domain>` (only while inbound mail is enabled for the domain, when `Hostname` is a fully qualified name) | `10 <Hostname>` | no |
  | `imaps_srv` | `SRV` `_imaps._tcp.<domain>` (while the domain receives mail here and mail apps are served, when this server has a public name) | `0 1 <MailClients:ImapPort> <MailClients:Hostname>` | no |
  | `submissions_srv` | `SRV` `_submissions._tcp.<domain>` (while the domain receives mail here, when this server has a public name) | `0 1 <MailClients:SubmissionPort> <MailClients:Hostname>` | no |
  | `autodiscover_srv`, `caldavs_srv`, `carddavs_srv` | `SRV` `_autodiscover._tcp.<domain>`, `_caldavs._tcp.<domain>`, `_carddavs._tcp.<domain>` (while the domain receives mail here and `Dashboard:PublicUrl` is an `https` address) | `0 1 <port> <host of Dashboard:PublicUrl>` | no |
  | `ptr` | `PTR` reverse name of `Delivery:PublicSendingIp`, else `Hostname` (when `Hostname` is a fully qualified name) | `Hostname` | no |

  `publishable` is false for the advice the customer cannot create in the domain's zone (`ptr`, and `bounce_mx` when the bounce domain is outside the domain); such records are checked and shown but do not count in "recommended" totals. `records[].status` says what the last check found: `ok` (as expected), `missing` (nothing of that kind at the name), `invalid` (a record exists but is malformed, or there are several where one is allowed, for example two SPF records), `mismatch` (a well-formed record with another value than expected: another DKIM key, another CNAME target, an SPF record that would not authorize our sending address, an older MTA-STS id, an MX or PTR naming another host) or `pending` (not looked up yet, or the lookup failed). DMARC and TLS-RPT accept any valid record, because the policy and the report address are the customer's to choose. The reverse DNS cannot be set in the customer's zone, so it is advice: the record is shown in the zone file as a comment.
- **(addition)** `GET /domains/{id}/records` → `{ id, name, readyToSend, checkedAt, records: [..as above..], zoneFile, mtaStsPolicy: { url, host, content } | null }`: everything to publish for the domain as records with their last check result, and as zone-file text (`zoneFile`, one `NAME TTL IN TYPE "value"` line per record, long TXT values split into 255-byte strings, SPF, DMARC, the reverse DNS and an out-of-zone bounce MX as comment lines so that importing the file cannot add a second record, a comment line per record saying whether it is required or recommended). `mtaStsPolicy` is the policy file EggMail serves for the domain when `Domains:MtaStsMode` is on (null otherwise). `?format=zone` answers only the zone file as `text/plain`. Nothing is looked up in DNS by this call; the dashboard shows it as copy-paste blocks.
- State machine (design §8): the first check is 90 s after creation, then every 90 s for 15 minutes, every 15 minutes for 24 hours, then hourly; verified domains are checked daily. `Pending`, `Verifying` and `Failed` block sending (`403 domain_not_verified`); `TemporaryFailure` keeps sending. A verified domain moves to `temporary_failure` after two consecutive failed checks (the first is confirmed after 15 minutes), and to `failed` with `sendingPaused: true` after 72 hours of that; when the records return it is `verified` again and the pause is lifted. A DNS outage (SERVFAIL, timeout) never changes the state. `lastError` names the first missing or wrong required record.
- `POST /domains/{id}/verify` (the dashboard's **Check DNS** button; rate limited to once per 30 s per domain, counting scheduled checks: `429 rate_limited` with `Retry-After`) → the domain object after an immediate check: every record looked up, its status and the value found stored, the domain state updated.
- **Registering domains without the API:** `Domains:Bootstrap` (environment variable `Domains__Bootstrap`) registers domains at start and logs their records; `mta domains records DOMAIN` prints them again ([operations.md](operations.md#adding-a-sending-domain-and-its-dns-records)).
- `POST /domains/{id}/dkim/rotate` publishes selector N+1 (`egg<YYYYMM>`, with `-2`, `-3`, ... when that month's name was used; names are never reused). The new key is listed in `records` and `dkimKeys` as advice and does **not** sign yet: the current key keeps signing, so a record that is not published yet cannot break DKIM. When a check finds the new record in DNS, signing switches to it and the old key is retired but stays published (and checked as advice) for 7 days, then drops out of `records`. Rotating while a rotation is pending is `409 conflict`. **(addition)** `DELETE /domains/{id}/dkim/rotate` cancels a pending rotation (the unused key is deleted, `404` when none is pending; the selector name is not reused).

## Inbound mail (`inbound:read` and `inbound:write` scopes)

**(addition, decision 95)** Receiving mail for a domain: the settings of the domain, its routes, and the received messages. The design is [design.md section 11](design.md#11-inbound-mail). Reading needs the scope **`inbound:read`**, changing needs **`inbound:write`** (a key may hold both; write does not imply read), or a dashboard session. **`inbound:write` controls where future mail goes** (a route sends every matching message to its webhook or forward targets), so it is as sensitive as `inbound:read`; a route whose action is `forward` also needs the **`send`** scope **when it is created or its action is changed**: a key with `inbound:write` but without `send` can still change `enabled`, `order`, `name` or `match` of an existing forward route, and so can redirect which mail the route takes (not where it goes). Everything behaves identically on both backends and in both history modes, and is tenant scoped: another tenant's domain, route or message is `404 not_found`, never `403`. The master switch `Inbound:Enabled` does not change the API: with it off, settings and routes can be prepared and read, messages are simply never received. `GET /capabilities` reports the switch as `inbound: { enabled }` (added with the receive path).

Conventions: wire words are lower-case (`record_only`, `flag`, `reject`; `webhook`, `forward`, `store`, `discard`, and `gateway` for a message that a [linked server](#linked-servers-addition) fetches; `catch_all`, `address`, `wildcard`; `json`, `raw_mime`; `pending`, `done`, `failed`; verdicts `none`, `pass`, `fail`, `softfail`, `neutral`, `temperror`, `permerror`, `policy`); members are camelCase; lists of routes are bare arrays and message lists are `{ items, next_cursor }`. The `flag` action and `dmarcFlagged` are about DMARC: a failing message is accepted and flagged, nothing is ever quarantined (moved aside).

### Settings of a domain

- `GET /domains/{id}/inbound` (`inbound:read`) → `{ domainId, enabled, dmarcAction, maxMessageBytes, maxMessagesPerMinute, maxMessagesPerMinutePerRemote, maxStoredBytes, retentionDays, updatedAt, effective: { maxMessageBytes, maxMessagesPerMinute, maxMessagesPerMinutePerRemote, maxStoredBytes, retentionDays }, mx: { host, priority }, warnings? }`. A domain that was never configured answers `enabled: false`, `dmarcAction: "record_only"`, every limit `null` and `updatedAt: null`. A `null` limit means "the server value" and `effective` shows the number that applies, after the operator's ceilings (`retentionDays: 0` and `maxStoredBytes: 0` mean unlimited). `mx` is the advice for the domain's DNS: `host` is this server's `Hostname` (null while none is configured), `priority` 10; a `status` member (`ok`, `missing`, `invalid`, `mismatch`, `pending`, the words of every record) is added with the `inbound_mx` record. `warnings` is present only when there is something to say (`retention_unlimited`).
- `PATCH /domains/{id}/inbound` (`inbound:write`) takes any of the settings members: present members are replaced, `null` resets a limit to the server value, absent members are unchanged; the first `PATCH` creates the settings. Validation (`400 validation_failed`, field names as above): `dmarcAction` one of `record_only`, `flag`, `reject` (the error message lists them); `maxMessageBytes` 1024 to 1 GiB; `maxMessagesPerMinute` 1 to 100000; `maxMessagesPerMinutePerRemote` 1 to 10000; `maxStoredBytes` 1 MiB to 1 PiB or `0` for unlimited; `retentionDays` 0 to 36500, **`0` keeps messages forever** (the response then carries `warnings: [ { code: "retention_unlimited", message } ]`, like every retention knob). **A tenant can only lower the operator's limits** (`Inbound:MaxMessageSize`, `Inbound:MaxMessagesPerMinute`, `Inbound:MaxMessagesPerMinutePerRemote`, `Inbound:MaxStoredBytesPerDomain`, `Inbound:MaxRetentionDays`): a value above one is `400 validation_failed` naming the member and the key, and "unlimited" and "forever" are refused under a finite ceiling. `enabled: true` needs a verified domain (`verified` or `temporary_failure`): otherwise `403 domain_not_verified` with `reason: "inbound_domain_not_verified"`; it is refused with `400 validation_failed` on `enabled` for the bounce domain (`Delivery:BounceDomain`) and for a return-path host, which only ever receive signed bounces. **The ceilings are checked only for the members the request names**: a stored value that a ceiling lowered later now exceeds does not block a request that does not touch it, so `{ "enabled": false }` always works. Disabling is always allowed and keeps the routes and the stored messages. The domain's settings and routes are deleted with the domain; a domain that still has stored messages is not deleted without `purgeInbound=true` (see Domains).

### Routes of a domain

- `GET /domains/{id}/inbound/routes` (`inbound:read`) → bare array of routes in evaluation order; `POST` (`201`), `GET /domains/{id}/inbound/routes/{routeId}`, `PATCH` (`name`, `order`, `enabled` one by one; a `match` or an `action` in the request replaces the whole match or the whole action, so it must be complete), `DELETE` (`204`, `404` when unknown); the changes need `inbound:write`. At most 100 routes per domain (`Api:MaxInboundRoutesPerDomain`; `409 conflict`, `reason: "route_limit"`).
- Route object: `{ id, domainId, name, order, enabled, match: { kind, localPart, plusAddressing }, action: { kind, webhookEndpointId, webhookFormat, forwardTo }, createdAt, updatedAt }`. Create takes `{ name?, order? (default 100), enabled? (default true), match: { kind, localPart?, plusAddressing? }, action: { kind, webhookEndpointId?, webhookFormat? (default json), forwardTo? } }`. `match.kind` `catch_all` takes no `localPart`; `address` takes one local part (lower-case, characters of the RFC 5322 atom set and `.`); `wildcard` takes a pattern with 1 to 3 `*` and at least one other character. `plusAddressing` also compares the local part without its `+tag`. `action.kind` `webhook` needs `webhookEndpointId` (an endpoint of the tenant: unknown or foreign is `400 validation_failed` on `action.webhookEndpointId`); `forward` needs 1 to 10 distinct valid addresses in `forwardTo` (`forwardTo[i]` names a bad one), **none in the route's own domain and none in a domain that is inbound-enabled on this server** (a forward there would loop; `action.forwardTo[i]`; domains compare in A-label form), and the **`send`** scope on the key creating or changing the action (`403 forbidden` otherwise); `store` and `discard` take no target. Validation errors name the field as `match.localPart`, `action.forwardTo[1]`, and so on. **Warnings** (the route is saved): a `forward` route on a domain whose last check shows the `spf` record not `ok` comes back with `warnings: [ { code: "spf_not_ok", message } ]`, because the forwarded copy has this domain in its envelope and SPF at the final receiver will not pass without it (design section 11.7).
- **The first enabled route that matches wins** (lowest `order`, then lowest id); nothing else ranks routes. A recipient no enabled route matches is refused with `550 5.1.1` at RCPT (except `postmaster`, which is accepted and stored). The action that runs for a message is the route's current one (it is read when the action runs); a route that is disabled or changed while messages are pending still serves those, and a deleted route fails them with `route_deleted`.
- `DELETE /webhooks/{id}` is `409 conflict` (`reason: "webhook_endpoint_in_use"`, `routes: [..ids..]`) while a route's webhook action names the endpoint; the check and the delete are one storage write.
- `GET /domains/{id}/inbound/routes/match?address=support%2Bx%40example.com` (`inbound:read`) → `{ address, domainEnabled, route: Route | null, reply }`, what the receive path would answer for that recipient: `reply` is `"250"`, `"550 5.1.1"` (domain enabled, no route; `postmaster` has no route and is still `"250"`: it is accepted and stored), `"550 5.7.1"` (domain not enabled) or `"450 4.2.1"` (domain enabled, but its verification lapsed or the tenant is suspended: the receive path keeps the mail waiting instead of refusing it). Nothing is sent or stored. `400 validation_failed` on `address` when it is not an address at this domain.

### Received messages

- `GET /inbound/messages?domainId=&recipient=&sender=&subject=&route=&action=&state=&dmarc=&dmarcFlagged=&from=&to=&limit=&cursor=` (`inbound:read`) → `{ items: [InboundMessage], next_cursor }`, newest first, `limit` 1 to 200 (default 50). `domainId` is a domain id, `recipient` and `sender` match the whole address ignoring case, `subject` is a substring (ASCII case-insensitive), `route` a route id, `action` an action kind, `state` an action state, `dmarc` a verdict, `dmarcFlagged` `true`/`false`, `from`/`to` are `[from, to)` timestamps. An admin names the tenant with `X-Tenant-Id`, as everywhere; there is no all-tenants search.
- `InboundMessage` = `{ id, domainId, domain, receivedAt, remoteIp, helo, tls, from, to, subject, size, auth: { spf: { result, domain }, spfHelo: { result }, dkim: { result, domain }, dmarc: { result, policy }, arc: { result } }, dmarcFlagged, routeId, action: { kind, state, attempts, retryGeneration, nextAttemptAt, finishedAt, lastError, forwardMessageId, note?, currentKind? }, hasRaw }`. **`action.kind` is the action the message was given when it was received; the action that runs is its route's current one**, so the detail endpoint adds `action.currentKind` (what the route does now; absent in list entries, for a deleted route and for the implicit postmaster delivery). `action.note` is set when the action finished `done` but something happened the tenant should know: `all_targets_suppressed` (every forward target is on the suppression list; nothing was sent), `route_is_now_store` or `route_is_now_discard` (the route was changed while the message waited; nothing was delivered and the body stays until retention). `from` is the envelope sender (empty for the null reverse-path), `to` the envelope recipient, `routeId` null for the implicit `postmaster` delivery. One message is one recipient: a mail sent to two addresses of the domain is two messages (design section 11.6).
- `GET /inbound/messages/{id}` (`inbound:read`) → the message plus `content`: `{ state: "available" | "no_body", headers: [ { name, value } ], text?, html?, truncated, attachments: [ { index, filename, content_type, size, content_id, disposition } ] }`, parsed from the stored copy with bounded work (`truncated` when text or HTML were cut at 256 KiB; a message that exceeds the parser's limits answers `state: "available"` with only `headers`). `no_body` is a discarded message, a completed forward (the body is freed), an expired one, or one kept for a linked server: it is encrypted, has no subject here, and only that server reads it. All text is untrusted input: clients must escape it, and HTML only renders in a sandbox.
- `GET /inbound/messages/{id}/raw` (`inbound:read`) → the stored message (with the `Received` and `Authentication-Results` headers the server added), `Content-Type: message/rfc822`, `Content-Disposition: attachment; filename="<id>.eml"`, `X-Content-Type-Options: nosniff`, `Content-Security-Policy: default-src 'none'; sandbox`, `Cache-Control: no-store`. `410 Gone` with code `inbound_body_gone` when there is no body.
- `GET /inbound/messages/{id}/attachments/{index}` (`inbound:read`) → the decoded attachment, always `Content-Type: application/octet-stream`, `Content-Disposition: attachment` with a sanitized file name, `X-Content-Type-Options: nosniff`, `Content-Security-Policy: default-src 'none'; sandbox`, `Cache-Control: no-store`; the sender's claimed type is in `X-Original-Content-Type`. This is what the `url` of a webhook payload's attachment refers to. `404 not_found` for an index the message does not have, `410 inbound_body_gone` without a body.
- `DELETE /inbound/messages/{id}` (`inbound:write`) → `204`, `404`. Removes the message and its body at once, whatever its action state (an attempt in flight finishes harmlessly).
- `DELETE /inbound/messages?<filters>` (`inbound:write`) → `200 { deleted }`: erasure of everything of the tenant that matches the filters (`domainId`, `recipient`, `sender`, `subject`, `route`, `action`, `state`, `dmarc`, `dmarcFlagged`, `from`, `to`, the same as the search). **At least one filter is required** (`400 validation_failed`, field `filter`): there is no call that empties a whole tenant by accident (delete the domain with `purgeInbound=true` to remove everything of a domain). Done in batches of at most 100 messages and 64 MiB of bodies with a short pause between them, so a large erasure does not stall intake; it can take a while and a request that is cancelled stops after the current batch (call it again to continue).
- `POST /inbound/messages/{id}/retry` (`inbound:write`) → `202` `{ id, action: { state: "pending", ... } }`: puts a failed or finished **webhook or forward** action back to pending, due now, attempts reset, `retryGeneration` + 1 (a retried webhook has a new `webhook-id`, design section 11.7). `409 conflict` with `reason`: `not_retryable` (store, discard, or the body is gone) or `already_pending`; `404` when unknown.
- `GET /inbound/usage?domainId=` (`inbound:read`) → `{ messages, bodyBytes, pending, failed, oldestPendingAt }` for the tenant (or the domain). The dashboard's inbound page and the stored-bytes limits read the same numbers.

### Webhook events and records of inbound

- **Webhook event types** for inbound: `inbound.message.received` is the body of the POST that a route's `webhook` action makes to the endpoint it names (whatever the endpoint subscribes to; it is not an event type an endpoint can subscribe to), and `inbound.action.failed` (`data`: `inbound_id`, `route_id`, `action`, `error`, `attempts`) goes to the tenant's endpoints that subscribe to it or to `*` when an action gave up. **The inbound webhook call** is signed like every webhook (`webhook-id`, `webhook-timestamp`, `webhook-signature`, the endpoint's secrets, HMAC over the exact body). `webhook-id` is `evt_<inbound id>`: automatic retries repeat it (deduplicate on it), and a manual retry in the dashboard or `POST /inbound/messages/{id}/retry` sends `evt_<inbound id>-<n>` (a new event on purpose). A 2xx within `Webhooks:Timeout` is success; anything else (including a redirect) is retried 5 s, 5 m, 30 m, 2 h, 5 h, 10 h and 10 h after the failures, then the message's action is `failed` (`action.lastError` is a code such as `webhook_http_503`). A `410` switches the endpoint off. **Format `json`:** `{ id, type, timestamp, data }` with `data` `{ inbound_id, domain, route_id, received_at, size, dmarc_flagged, retry_generation? (after a manual retry), connection { remote_ip, helo, tls }, envelope { from, to }, auth { spf { result, domain }, spf_helo { result }, dkim { result, domain }, dmarc { result, policy }, arc { result } }, message { message_id, subject, from, to[], cc[], reply_to, date, in_reply_to, references[], text, html, headers[ { name, value } ], truncated }, attachments[ { index, filename, content_type, size, content_id, disposition, url } ], raw_url }`. `text` and `html` are each cut at `Inbound:Webhook:MaxTextBytes` (`truncated: true`), `headers` are the decoded header fields (at most 200, about 256 KiB in all); **attachments are never in the payload**: `url` (prefixed with `Inbound:ApiBaseUrl` when the operator set it) is fetched with an API key that has `inbound:read`, and so is `raw_url`. **Format `raw_mime`:** the body is the stored message as is (`Content-Type: message/rfc822`, signed over those bytes) and the envelope and verdicts are headers `EggMail-Inbound-Id`, `EggMail-Envelope-From`, `EggMail-Envelope-To`, `EggMail-Remote-Ip`, `EggMail-Spf`, `EggMail-Dkim`, `EggMail-Dmarc`, `EggMail-Arc`, `EggMail-Dmarc-Flagged`; address and name values are percent-encoded UTF-8 (decode them before use). A message over `Inbound:Webhook:MaxRawMessageBytes` (10 MiB) is not sent in this format (`action.lastError` `too_large_for_raw_webhook`; use `json` or the download). **Every field of a received message is attacker-controlled**: validate and escape it before you use it in HTML, SQL or a shell.
- **Domain records (implemented with the dashboard change):** while inbound is enabled for a domain, `records` (see Domains) gains `purpose: "inbound_mx"`, `type: "MX"`, `host: <domain>`, `value: "10 <Hostname>"`, `required: false`, `publishable: true`: advice, because the domain may keep another mail host, and it disappears when inbound is switched off. In the zone file text it is a comment, like SPF and DMARC, because a second set of MX records would split the domain's mail between two providers. The record is checked like the others, with the preference taken into account (`ok` when `Hostname` is among the MX hosts with the lowest preference number, so this server receives its share of the mail; `missing`; `mismatch` when the MX names other hosts only or another host has a lower number, which is then what senders try first); it appears only while `Hostname` is a fully qualified name. Its note repeats what the dashboard says: `Hostname` needs an `A`/`AAAA` record, port 25 must be reachable from the Internet, and an MTA-STS policy of the domain must list the host in its `mx:` lines.

## Suppressions (`suppressions` scope)

`GET /suppressions?cursor=&limit=` (`limit` 1 to 500, default 50; ordered by address) → `{ items: [{ address, reason, createdAt, source }], next_cursor }`, `POST /suppressions` `{ "address": "...", "reason": "manual" }` (`201`, or `200` when the address was listed and is updated), `DELETE /suppressions/{address}` (`204`, `404` when not listed). Reasons: `manual` (default), `bounce`, `complaint`, `unsubscribe`. Addresses are lower-cased.

## Webhooks (`webhooks` scope)

- `GET/POST /webhooks`, `GET/PATCH/DELETE /webhooks/{id}`. Create: `{ "url": "https://...", "event_types": ["message.delivered", ...] }` → `201` with the signing secret once (`secret`, `whsec_...`). **(addition)** Object: `{ id, url, event_types, enabled, disabledReason, disabledAt, createdAt, secretRotationPending, secret? }`. Event types: `message.delivered`, `message.deferred`, `message.bounced`, `message.expired`, `message.suppressed`, `message.complained`, `message.cancelled` **(addition, decision 86)**, `inbound.action.failed` **(decision 97)**, `webhook.endpoint.disabled`, `webhook.test`, or `*` for all. `message.cancelled` has the shape of the other `message.*` events, `data` `{ message_id, delivery_id, from, recipient, attempt, possible_duplicate? }` (`attempt` is the number of attempts made before the cancel, 0 when none; `possible_duplicate: true` when an earlier attempt's outcome was unknown) and is published once per cancelled recipient. `PATCH` takes `url`, `event_types`, `enabled` (re-enabling clears the disabled reason). At most 50 endpoints per tenant (`Api:MaxWebhooksPerTenant`). **(addition)** `message.bounced` and `message.complained` that come from an asynchronous report have `data` `{ message_id, recipient, original_message_id, enhanced_code, response, feedback_type, asynchronous: true }`: `message_id` is this server's id of the message when the report could be attached to it (see `/messages`) and `null` otherwise (with `History:Mode=StatsOnly`, or a bounce address issued before decision 92; otherwise a report is published only when the history confirms its recipient, decisions 112 and 113); `original_message_id` is the `Message-ID` header the report quoted.
- HTTPS only unless the operator allows http (`Webhooks:AllowHttp`); the SSRF guard refuses localhost, non-public addresses (loopback, private, link-local including `169.254.169.254`, unique-local, multicast) and credentials in the URL at registration, and again for every resolved address at delivery. Internal endpoints need the tenant allowlist (**addition**: tenant setting `Webhooks:AllowedNetworks`, a comma separated CIDR list that **only an administrator can set**, so a tenant cannot lift its own protection).
- `POST /webhooks/{id}/rotate-secret` returns the endpoint with the new secret; deliveries are signed with the new and the previous secret (at most two) until the old one is removed with **(addition)** `DELETE /webhooks/{id}/previous-secret` (`204`, `404` when no rotation is pending). `POST /webhooks/{id}/test` queues a `webhook.test` event to that endpoint whatever it subscribes to (`202` `{ outboxId, status }`; `409` when the endpoint is disabled).
- `GET /webhooks/{id}/attempts?limit=` (1 to 200, default 50) → the attempt log, newest first: `[ { id, outboxId, eventType?, at, status, durationMs, errorClass, snippet } ]` (status null on a network error, snippet ≤ 1 KB). **(addition)** `eventType` is the event type of the outbox item, read from the outbox when the log is listed; it is omitted once retention has deleted the item (`Webhooks:OutboxRetentionDays`, finished items only), so keep that at least as long as `Webhooks:AttemptLogDays`.
- `POST /webhook-events/{outboxId}/replay` re-queues a finished or failed delivery of the tenant (`202` `{ outboxId, status }`; `404` for a pending, unknown or foreign one).

## Credentials (`keys` scope)

`GET/POST /api-keys`, `DELETE /api-keys/{id}` (create returns the key once as `key`; **(addition)** object `{ id, name, prefix, scopes, createdAt, lastUsedAt, key? }`; `DELETE` revokes, revoked keys are no longer listed; a key can only create keys with scopes it has itself; at most 100 active keys per tenant, `Api:MaxApiKeysPerTenant`) and `GET/POST /smtp-credentials`, `DELETE /smtp-credentials/{id}` (SMTP AUTH users for this tenant; creating one needs the `send` scope as well as `keys`, because the credential can send mail; create takes `{ "username": "..." }` (3 to 64 of `A-Za-z0-9._@-`, unique on the server) and returns a generated password once as `password`; object `{ id, username, createdAt, enabled, password? }`; at most 100 per tenant, `Api:MaxSmtpCredentialsPerTenant`). Both lists are bare arrays.

## Mailboxes (`mailboxes` scope, **addition**)

A mailbox (decision 124) is an address people read and write mail with: in the webmail, through the [mail API](#mail-addition) or with a mail program. These endpoints manage mailboxes; they never show mail.

```json
{ "id": "…", "domainId": "…", "address": "anna@example.com", "displayName": "Anna Lee", "status": "active" | "suspended" | "deleted", "quotaBytes": 53687091200 | null, "dailySendLimit": 500 | null, "externalId": "…" | null, "createdAt": "…", "deletedAt": "…" | null, "aliases": ["hello@example.com"], "members": [{ "userId": "…", "userName": "anna", "externalId": "…" | null, "permission": "read" | "send" | "manage" }] }
```

- `GET /mailboxes?domainId=&status=&externalId=&userId=&limit=&cursor=` (`limit` 1 to 200, default 50; ordered by address) → `{ items, next_cursor }`, without `aliases` and `members`. Deleted mailboxes are listed only with `status=deleted`. With `externalId` or `userId` every match is in one page. `GET /mailboxes/{id}` → the whole object.
- `POST /mailboxes` `{ "address", "displayName"?, "aliases"?, "quotaBytes"?, "dailySendLimit"?, "externalId"?, "members"?: [{ "userId", "permission" }] }` → `201`, all of it or nothing. The domain must belong to the tenant; it need not be verified yet. The part before the `@` is 1 to 64 of `a-z0-9._-` (lower-cased; no dot at the ends, no two dots in a row, no `+`: mail to `anna+anything@` reaches `anna@`). At most 50 aliases and 200 members per mailbox, and `Api:MaxMailboxesPerTenant` mailboxes per tenant (`409`, `reason: "too_many_mailboxes"`).
- `PATCH /mailboxes/{id}` `{ "displayName"?, "status"?: "active"|"suspended", "quotaBytes"?, "dailySendLimit"?, "externalId"? }`; `null` clears a member. `quotaBytes` and `dailySendLimit` without a value follow `Mail:DefaultQuotaBytes` and `Mail:DailySendLimit`; only an administrator or an admin key can set more than those. The address of a mailbox never changes: add an alias, or create another mailbox.
- `DELETE /mailboxes/{id}` → `204`. The mail and the addresses are kept for 30 days, and `POST /mailboxes/{id}/restore` brings the mailbox back; after that both are deleted for good (`409`, `reason: "mailbox_expired"`). A deleted mailbox takes no other change (`reason: "mailbox_deleted"`).
- `POST /mailboxes/{id}/aliases` `{ "address" }` → the mailbox; `DELETE /mailboxes/{id}/aliases/{address}` → `204`.
- `PUT /mailboxes/{id}/members/{userId}` `{ "permission" }` → the member; `DELETE` → `204`. A member is a `tenant` or `member` user of the same tenant. `read`: read the mail; `send`: also organize it and write as the mailbox; `manage`: also change its signature.
- An address or an external id that is in use is `409 conflict` with `id`, the mailbox that has it, and `reason` `address_taken` (without an `id` when a linked server has it), `address_reserved` (it belongs to a deleted mailbox: restore that one) or `external_id_exists`.
- Every change writes one log line naming the caller and the mailbox.
- What a mailbox receives and sends, and when mail is spam, is described in the [operations guide](operations.md#mailboxes). A message sent from a mailbox is in `GET /messages` without its subject and content (`subject: null`, `content.state: "not_recorded"`): what people write is for the members of the mailbox.

## Company (**addition**)

What the administrators of a company decide for its people (decision 157). A `tenant` user reaches these endpoints with the scopes they were given, or with all of them; an API key with its scopes; an administrator and an admin key with `X-Tenant-Id`. Every change is in the [audit log](#audit-log-holds-and-search-compliance-scope). `409` answers name a `reason`.

### People (`people` scope)

```json
{ "id": "…", "userName": "anna@example.com", "name": "Anna Lee" | null, "role": "tenant" | "member", "scopes": ["people", "domains"] | null, "enabled": true, "hasSecondFactor": false, "externalId": "…" | null, "createdAt": "…", "mailboxes": [{ "id", "address", "permission" }], "mayChange": true }
```

- `GET /people` → `{ items, next_cursor: null }`, everybody of the company; `GET /people/{id}`.
- `POST /people` `{ "name"?, "userName"?, "password"?, "role"?, "scopes"?, "externalId"?, "mailbox"?: { "address"?, "quotaBytes"? } }` → `201`. A person and their mailbox in one step: with `mailbox` the person manages a new mailbox at that address (needs the scope `mailboxes` too), and `userName` may be left out, it is the address then. Without a `password` one is made, returned once as `password`, and has to be replaced at the first sign-in. `role` is `member` (the default: mail only) or `tenant`; `scopes` limits what a `tenant` may do, `null` is everything.
- `PATCH /people/{id}` `{ "name"?, "enabled"?, "role"?, "scopes"?, "externalId"? }`. New rights, and disabling, end the sessions of the person. A disabled person is out of mail programs, access tokens and AI connections too.
- `DELETE /people/{id}` → `204`: the account, its contacts and calendars. Mailboxes stay.
- `POST /people/{id}/reset-password` `{ "password"? }`, `DELETE /people/{id}/sessions` (signs out of the web apps everywhere; app passwords stay), `DELETE /people/{id}/second-factors` (a lost phone).
- Nobody gives rights they do not have, changes somebody with more rights (`403`, `reason: "more_rights"`), or removes their own account (`409`, `own_account`) or the last administrator with every right (`last_admin`).

### Groups (`people` scope)

An address that reaches several people. `{ id, domainId, address, name, whoMayWrite: "everyone" | "company" | "members", isModerated, externalId, createdAt, members: [{ address, isModerator }] }`.

- `GET /groups`, `POST /groups`, `GET`, `PATCH` and `DELETE /groups/{id}`. A member is any address: a person, somebody outside, or another group (3 levels deep). At most 1,000 groups with 2,000 members each.
- Mail from outside to a group that takes mail of the company only is refused with `550`. With `isModerated` the mail waits until a member with `isModerator` decides, in the webmail or under [Mail](#mail-held-back).
- A copy keeps the sender. Members outside get it with a return path of this server and a signature of the group's domain, and the group adds a `List-Id` header.

### Policy

- `GET /policy` (any scope) and `PATCH /policy` with the members to change:

| Member | Scope | Meaning |
|---|---|---|
| `requiresSecondFactor` | `people` | everybody sets up a second step before their mail opens |
| `onlyCompanySignIn` | `people` | passwords of this server stop working (`409`, `reason: "no_identity_provider"` without a sign-in service) |
| `shortestPassword` | `people` | 10 to 128 |
| `allowsAppPasswords` | `people` | mail programs, calendars and contacts apps may sign in |
| `createsMailboxes` | `people` | a person the directory adds gets a mailbox |
| `forwarding` | `protection` | `anywhere`, `company` or `nobody`: where people may forward mail |
| `dangerousFiles`, `dangerousFileTypes` | `protection` | `hold`, `refuse` or `deliver` mail with files of these endings, also inside a ZIP |
| `peopleReleaseMail` | `protection` | people decide about mail a company rule held; never about a virus or a dangerous file |
| `marksExternalSenders` | `protection` | `isExternal` on mail from outside |
| `keepsMailDays`, `keepsDiscardedDays` | `compliance` | delete all mail, and mail in Spam and Trash, after so many days; `null` keeps it |
| `keepsAuditDays` | `compliance` | 400 by default |

### Mail rules, senders and quarantine (`protection` scope)

- `GET /mail-rules`, `POST /mail-rules`, `GET`, `PUT` and `DELETE /mail-rules/{id}`: `{ "name", "direction": "incoming" | "outgoing", "enabled", "order", "rule": { "matches": "all" | "any", "conditions": [..], "actions": [..], "stops" } }`, applied by `order`. At most 100 rules, each with at most 20 conditions and 1 to 10 actions. Without conditions a rule applies to every message.
  - A condition is `{ "look": "from" | "recipient" | "subject" | "body" | "attachment_name", "test": "contains" | "contains_not" | "is" | "begins_with" | "ends_with", "value" }`, the same with `"look": "header"` and `"name"`, `{ "look": "has_attachment" | "is_external" | "is_from_list", "value": true }` or `{ "look": "larger_than", "bytes" }`. Case does not matter.
  - An action is `{ "do": "refuse", "text" }`, `{ "do": "hold" }` and `{ "do": "treat_as_spam" }` (incoming only), `{ "do": "add_text", "atTop", "text" }`, `{ "do": "add_to_subject", "text" }` or `{ "do": "copy_to", "addresses" }`.
  - They apply to mail between people and the world, in and out. They do not apply to mail an application sends with an API key or an SMTP credential.
- `GET /senders`, `POST /senders` `{ "sender", "isTrusted" }`, `DELETE /senders/{id}`: an address or a domain that is refused for the whole company, or never treated as spam. A trusted sender counts only when SPF, DKIM or DMARC proves it.
- `GET /quarantine?limit=&cursor=` → held mail, newest first: `{ id, receivedAt, from, to, subject, size, reason: "virus" | "dangerous_file" | "company_rule" | "moderation", detail, heldFor: "mailbox" | "group" }`. `POST /quarantine/{id}/release` delivers it, `DELETE /quarantine/{id}` deletes it, `GET /quarantine/{id}/raw` downloads it. Held mail is deleted after `Inbound:RetentionDays`.

### Audit log, holds and search (`compliance` scope)

- `GET /audit?action=&actor=&object=&from=&to=&limit=&cursor=` → `{ items: [{ id, at, tenantId, actorKind, actorId, actor, address, action, objectKind, objectId, object, detail }], next_cursor }`, newest first: every change through the API, every sign-in and every failed one, and every look into somebody else's mail. `detail` names what was changed, never a secret. `GET /audit/export` gives the same as CSV. Entries cannot be changed or deleted before `keepsAuditDays`.
- `GET /holds`, `POST /holds` `{ "name", "mailboxIds"? }` (none: every mailbox, new ones too), `DELETE /holds/{id}` releases it. While a hold covers a mailbox nothing in it is deleted for good: what its owner deletes is kept aside, a deleted mailbox is not purged, and retention waits.
- `GET /compliance/messages?text=&mailboxId=&from=&after=&before=&attachment=&limit=&cursor=` searches the mail of the company, kept-aside mail included (`wasDeleted`): `{ mailboxId, mailbox, id, receivedAt, from, subject, snippet, size, attachmentCount, wasDeleted }`. `GET /compliance/messages/{mailboxId}/{messageId}/raw` downloads one, `GET /compliance/messages/export` all that were found, as one mbox file. Each of these is in the audit log with the words searched for. The operator of the server cannot use them, nor download held mail: an administrator and an admin key get `403` with `reason: "company_only"`.

### Sign-in service (`people` scope; changing it needs every scope)

- `GET /identity-provider` → `{ provider: { name, issuer, clientId, hasClientSecret, linksByAddress, enabled, changedAt } | null, callbackUrl, loginProvider, scimUrl }`. `PUT` `{ "name", "issuer", "clientId", "clientSecret"?, "linksByAddress", "enabled" }` (without `clientSecret` the stored one stays), `DELETE`. Any OpenID Connect service works: Microsoft Entra ID, Google Workspace, Okta, Keycloak. Register `callbackUrl` there. Whoever chooses the service decides who can sign in as whom, so `PUT` and `DELETE` need every right of the company (`403`, `reason: "more_rights"`).
- Signing in never makes an account. With `linksByAddress` a person of the company is found at the first sign-in by the address of the account there, unless the service says it did not verify it; afterwards only by the id of the service, so another account with the same address gets in nowhere.

### DMARC reports (`domains` scope)

- `GET /domains/{id}/dmarc-reports?days=` → `{ reportAddress, messageCount, passed, refused, sources: [{ source, messageCount, passed, refused }], reports: [{ id, reporter, name, beginsAt, endsAt, receivedAt }] }`: who sends with the name of the domain, from the reports other servers sent to `reportAddress`. `GET /domains/{id}/dmarc-reports/{reportId}` → its rows.

## Company directory (SCIM, **addition**)

`/scim/v2` lets Microsoft Entra ID, Okta and others add, change and disable people and groups by themselves (SCIM 2.0, RFC 7643 and 7644; decision 159). Sign in with an API key that has the scope `people` (`Authorization: Bearer`).

- `Users` and `Groups` with `GET` (also `filter` with `eq`, `startIndex`, `count`), `POST`, `PUT`, `PATCH` and `DELETE`; `ServiceProviderConfig`, `ResourceTypes` and `Schemas`.
- `userName` is the name to sign in with. A person whose address is on a domain of the company gets a mailbox when the policy says `createsMailboxes`. `active: false` disables them and signs them out. A group gets an address made from its `displayName` on the first domain of the company; only people of the company can write to it until somebody changes that. Its members are people.
- Not there: bulk requests, sorting, ETags, changing passwords.

## Mail (**addition**)

Reading and writing the mail of a [mailbox](#mailboxes-mailboxes-scope-addition) (decision 126). For people only: a signed-in `tenant` or `member` user, or an access token of one. Administrators, API keys and admin keys get `403 forbidden`: whoever runs the server manages mailboxes but reads nobody's mail here. `X-Tenant-Id` is ignored. Every path below starts with `/mail/mailboxes/{id}` unless it says otherwise.

A person needs a membership of the mailbox: `read` for what only reads, `send` for everything else, `manage` for the signature. Without the permission the answer is `403` with `reason: "permission_missing"`; a mailbox the person is no member of is `404`, like one that does not exist. A suspended mailbox can be read, nothing else (`409`, `reason: "mailbox_suspended"`). What would make a mailbox larger than its quota is `409` with `reason: "mailbox_full"`.

### Mailboxes and folders

- `GET /mail/mailboxes` → `{ items: [mailbox], next_cursor: null }`, and `GET /mail/mailboxes/{id}`: `{ id, address, displayName, aliases, permission, isShared, status, quotaBytes, usedBytes, messageCount, unseenCount, changeSequence }`. `isShared` says that other people are members too; `unseenCount` counts the inbox.
- `GET /members` → `{ items: [{ userName, permission, addedAt, isMe }], next_cursor: null }`, the first one added first: everyone who can open the mailbox. Each member may see it, so nobody is given access unnoticed.
- `GET /signature` → `{ html, onNewMail, onReplies }`; `PUT /signature` with the same members (`html` is required and may be empty, at most 50,000 characters). It is kept for the writing apps, which put it into the message; sending never adds it.
- `GET /contacts?q=&limit=` (`limit` 1 to 50, default 10) → `{ items: [{ name?, address }] }`: people the mailbox has written to, the likeliest first, then the person's own contacts and the people of the company.
- `GET /folders` → `{ items: [{ id, role, name, messageCount, unseenCount, changeSequence }] }`. `role` is `inbox`, `sent`, `drafts`, `archive`, `spam`, `trash`, `snoozed` or `scheduled` (both only once they are used) or `null`. A `/` in a name puts a folder inside another.
- `POST /folders` `{ "name" }` → `201`; `PATCH /folders/{folderId}` `{ "name" }`; `DELETE /folders/{folderId}` → `204`, its mail moves to Trash. `409` with `reason` `name_taken`, `too_many_folders` or `protected_folder` (a standard folder, or one with folders inside).
- `POST /folders/{folderId}/empty` → `{ deleted, hasMore }` deletes the mail of Trash or Spam for good, 10,000 messages a call: repeat while `hasMore` (`409`, `reason: "not_trash_or_spam"` for other folders).

### Reading

- `GET /threads?folderId=&limit=&cursor=` (`limit` 1 to 200, default 50) → the conversations with mail in the folder, newest first: `{ id, folderId, latestAt, messageCount, folderMessageCount, unseenCount, participants: [{ name?, address, isMe }], isFlagged, hasDraft, hasAttachment, keywords, latest: MessageSummary }`. `messageCount` counts the whole conversation as `GET /threads/{threadId}` shows it; `folderMessageCount` and `unseenCount` count its mail in this folder. `participants` holds at most five people: the first and the latest four.
- `GET /threads/{threadId}?folderId=` → `{ id, messages: [MessageSummary] }`, oldest first. Mail in Trash and Spam is left out unless `folderId` names that folder.
- `GET /messages?q=&folderId=&from=&seen=&flagged=&attachment=&after=&before=&label=&includeDiscarded=&limit=&cursor=` → `{ items: [MessageSummary], next_cursor }`, newest first. `q` (at most 500 characters) finds the beginnings of words, whatever their accents or case, in the subject, the people, the file names and the text. It also understands `from:lan`, `has:attachment`, `is:unread`, `is:read`, `is:flagged`, `before:2026-10-01`, `after:2026-10-01`, `label:<name>`, `in:<role or name of a folder>` and `in:anywhere`; a parameter wins over the same condition in `q`. Trash and Spam are searched only when named, or with `includeDiscarded=true`.
- **MessageSummary** = `{ id, threadId, folderId, kind: "received"|"sent"|"draft"|"imported"|"notice", receivedAt, sentAt, subject, from: { name?, address } | null, recipients: [..], recipientCount, snippet, size, isSeen, isFlagged, isAnswered, isForwarded, isDraft, attachmentCount, deliveryState, keywords, isExternal, changeSequence }`. `keywords` holds those of [labels](#labels-templates-and-times). `recipients` holds at most five. `deliveryState` of a sent message is `sending`, `queued`, `delayed`, `delivered`, `partly_delivered` or `failed`, otherwise `null`.
- `GET /messages/{messageId}` → the summary and `{ sender, replyTo, to, cc, bcc, messageId, inReplyTo, references, text, html, isTruncated, attachments: [{ section, fileName, contentType, size, isInline, contentId }], verdict, delivery: { state, recipients } | null, draft, receiptAskedBy, asksForReceipt, unsubscribe: { isOneClick, mailto, page } | null, hasInvitation }`. **`html` is what the sender wrote: clean it and show it in a sandbox that runs no script and loads nothing from outside.** `text` and `html` are cut at 1 MiB (`isTruncated`). Reading does not mark a message as seen.
- `GET /messages/{messageId}/raw` → the message as `message/rfc822`. `GET /messages/{messageId}/attachments/{section}` → one part. Both are downloads that no browser runs (`Content-Disposition: attachment`, `application/octet-stream` for parts, `Content-Security-Policy: sandbox`); the type the sender named is in `X-Original-Content-Type`. `410 object_missing` when the object storage has lost the message.

### Organizing

- `POST /messages/update` `{ "messageIds": [..] | "threads": { "folderId", "ids": [..] }, "isSeen"?, "isFlagged"?, "moveToFolderId"?, "addLabelIds"?, "removeLabelIds"? }` → `{ changed: [{ id, threadId, folderId, previousFolderId, isSeen, isFlagged, keywords, changeSequence }] }`. At most 1,000 messages or 200 conversations (their mail in that folder). A message that is gone is left out of the answer. Moving received mail into Spam, or out of it to another folder than Trash, teaches the spam filter when it has a `LearnUrl`.
- `POST /messages/delete` `{ "messageIds" | "threads" }` → `{ deleted }`, for good and only from Trash, Spam and Drafts (`409`, `reason: "not_in_trash"`): move other mail to Trash first.

### Labels, templates and times

- `GET /labels`, `POST /labels` `{ "name", "color"? }`, `PATCH` and `DELETE /labels/{labelId}` → `{ id, name, color, keyword }`. A message carries the `keyword`, which IMAP programs see too. Colors: `gray`, `red`, `orange`, `yellow`, `green`, `teal`, `blue`, `purple`, `pink`. At most 100.
- `GET /templates`, `POST /templates` `{ "name", "subject"?, "html"? }`, `PUT` and `DELETE /templates/{templateId}`. At most 100.
- `POST /messages/snooze` `{ "messageIds" | "threads", "until" }` moves mail into the folder `snoozed`; at that time it comes back to where it was, unread and on top. Moving it out before ends the snooze.
- `POST /drafts/{messageId}/schedule` `{ "sendAt" }` checks the draft as sending does and keeps it in the folder `scheduled` until then; `DELETE` makes it a draft again (`409`, `reason: "not_scheduled"` when it has gone out). A message that cannot be sent at its time goes back to Drafts, and a notice says why.
- `GET /timers` → `{ items: [{ messageId, kind: "snooze" | "send", dueAt }] }`. Times are at most a year ahead and are kept to the minute.

### Rules, replies and forwarding

These need the permission `manage` to change.

- `GET /rules`, `POST /rules`, `PUT` and `DELETE /rules/{ruleId}`: like the [rules of a company](#mail-rules-senders-and-quarantine-protection-scope) without `direction`, for mail that arrives in this mailbox. Actions: `{ "do": "move_to", "folderId" }`, `{ "do": "label", "labelId" }`, `mark_read`, `flag`, `delete` (into Trash), `never_spam`, `{ "do": "forward", "addresses" }`. A rule needs a condition. At most 100.
- `GET /auto-reply`, `PUT /auto-reply` `{ "isOn", "startsAt", "endsAt", "subject", "text", "onlyCompany" }`: each person gets the reply once a week. Mailing lists, automatic mail, spam and mail that does not name the mailbox get none (RFC 3834).
- `GET /forwarding`, `PUT /forwarding` `{ "addresses", "keepsCopy" }`, at most 5. `403` with `reason: "forwarding_not_allowed"` where the policy of the company forbids it.
- `GET /senders`, `POST /senders`, `DELETE /senders/{senderId}` (permission `send`): mail from a blocked sender goes to Spam, from a trusted one never.

### Mail held back

- `GET /quarantine` → mail that was held on its way to the mailbox, as under [Company](#mail-rules-senders-and-quarantine-protection-scope). `POST /quarantine/{messageId}/release` and `DELETE /quarantine/{messageId}` for what a company rule held; otherwise `403` with `reason: "administrator_decides"`.
- `GET /mail/moderation` → mail that waits for the person as moderator of a group; `POST /mail/moderation/{messageId}/release`, `DELETE /mail/moderation/{messageId}`.

### Answering what a message asks

- `POST /messages/{messageId}/receipt` `{ "isSent" }` answers a request for a read receipt, once. Nothing is ever sent without this call.
- `POST /messages/{messageId}/unsubscribe` tells the sender of a mailing list with one click (RFC 8058); `409` with `reason` `not_one_click` or `sender_did_not_answer`.
- `GET /messages/{messageId}/invitation` → `{ method, event, eventId, myAnswer, canAnswer, isOutdated, conflicts }`; `POST` `{ "answer": "accepted" | "tentative" | "declined", "calendarId"?, "language"? }` answers the organizer by mail and puts the event into the calendar.

### Writing

```json
{ "from": "hello@example.com", "to": ["Lan <lan@example.org>"], "cc": [], "bcc": [], "subject": "Offer", "text": "…", "html": "<p>…</p>",
  "attachments": [{ "uploadId": "…", "contentId": "logo" }, { "messageId": "…", "section": "2" }],
  "original": { "id": "…", "action": "reply" | "forward" }, "draftId": "…", "asksForReceipt": false }
```

Every member is optional except one recipient when sending. `from` is the address of the mailbox (the default) or one of its aliases; the name shown is always the mailbox's. Without `text` it is made from `html`. An attachment is an upload, or a part of a message of the same mailbox (to forward it, or to keep it when a draft is saved again); with `contentId` the HTML shows it as `cid:logo`. `original` keeps the message in the conversation of the one it answers or forwards, and marks that one when the message is sent.

- `POST /uploads?fileName=` with the bytes of the file as the body and its type as `Content-Type` → `201` `{ id, fileName, contentType, size, expiresAt }`. An upload is kept for 24 hours and can be used more than once; `DELETE /uploads/{uploadId}` removes it. At most 200 MiB wait in a mailbox (`409`, `reason: "uploads_full"`).
- `POST /drafts` → `201`, `PUT /drafts/{messageId}` → `200`: the summary of the draft and its `attachments`. **Each save gives the draft a new `id`**; the one before is gone (`404`). Recipients that are not finished yet are kept as typed: `GET /messages/{messageId}` has them in `draft: { to, cc, bcc, original }`.
- `POST /send` → `202` `{ id, threadId, status: "queued" }`: the copy in the Sent folder, which then follows the delivery. `draftId` deletes that draft. `Idempotency-Key` works as in [Sending](#sending), for each mailbox by itself, so a retry after a lost connection does not send twice; `id` and `threadId` are `null` when the copy was deleted meanwhile. `403` with `reason: "sending_not_allowed"` when the mailbox may only receive; `429` with `reason: "daily_limit"`, `limit` and `Retry-After` when it has written to as many recipients as it may today (UTC).

### Contacts and calendars

They belong to the person, not to a mailbox, and phones and other programs use the same ones through CalDAV and CardDAV at `/dav/` with an app password.

- `GET /mail/contacts?q=&limit=`, `POST`, `GET`, `PUT` and `DELETE /mail/contacts/{contactId}`: `{ id, name, givenName, familyName, nickname, organization, title, emails: [{ value, kind }], phones, addresses, birthday, url, note, owner, mayChange }`; `owner` is the colleague who shares the contact, `null` for your own. `POST /mail/contacts/import` with a vCard file as the body → `{ imported, skipped }`; `GET /mail/contacts/export`.
- `GET /mail/directory?q=&limit=` → `{ items: [{ name, address, isGroup }] }`: the people and groups of the company.
- `GET /mail/calendars`, `POST` `{ "name", "color"? }`, `PATCH` and `DELETE /mail/calendars/{calendarId}`, `POST …/import` and `GET …/export` (iCalendar). Your own calendars come first, then those shared with you: `{ id, name, color, isDefault, access: "own" | "write" | "read", owner, sharedWith }`, where `sharedWith` counts the people you share it with. Only the owner renames or deletes one (`403`, `reason: "not_the_owner"`).
- `GET /mail/calendar-events?from=&to=` (at most 400 days) → every time an event takes place: `{ eventId, calendarId, occurrence, summary, location, startsAt, endsAt, start, end, isAllDay, isFree, isCancelled, isRepeating, reminders, hasAttendees, isOrganizer, myAnswer, isOwn, isPrivate, mayOpen }`. A private event in a calendar of somebody else has no `summary` and `mayOpen: false`: it only shows that they are busy. `start` and `end` are days for events of whole days; `end` is the day after the last one. `?q=` instead of the two times searches the titles and places of all events, whenever they take place: each event once (at most 200), a repeating one at its next time or its last one, oldest first; a private event of somebody else is never found.
- `POST /mail/calendar-events` `{ "calendarId"?, "mailboxId"?, "summary", "description"?, "location"?, "url"?, "start", "end", "timeZone"?, "isFree"?, "isPrivate"?, "recurrence"?, "reminders"?, "attendees"?: [{ "address", "name"?, "isOptional"? }], "sendsInvitations"?, "language"? }`. Times are `2027-03-01T09:00` in `timeZone`, or `2027-03-01`; `recurrence` is an RFC 5545 rule. Attendees get an invitation by mail from `mailboxId`.
- `GET`, `PUT` and `DELETE /mail/calendar-events/{eventId}`; `?occurrence=` with `scope=one` or `following` means one day of a series or it and all later ones. Attendees are told unless `sendsInvitations` is false. Somebody who was invited changes only `reminders` and `isFree`. `mayChange` in the answer says whether you may change it; if not, `403` with `reason: "read_only"`, or `"organizer_only"` for an event with guests in a shared calendar.
- `GET /mail/address-books` → `{ items: [{ id, name, access, owner, sharedWith }] }`: your own and those shared with you.
- `GET` and `PUT /mail/sharing/{collectionId}` for a calendar or an address book of your own: `{ "people": [{ "address" or "userId", "canWrite"? }] }` replaces the list, and both answer with `{ people: [{ userId, name, canWrite }] }`. `address` is a mailbox of the company; everybody who may manage that mailbox is added. At most 200 people. `DELETE /mail/sharing/{collectionId}` leaves one that somebody shares with you (`409`, `reason: "own_collection"` for your own).
- `GET /mail/free-busy?addresses=a,b&from=&to=` → `{ items: [{ address, isKnown, busy: [{ startsAt, endsAt }] }] }` for people of the company, without saying with what.

### Preferences and notifications

- `GET /mail/preferences`, `PATCH /mail/preferences` `{ "undoSeconds"?, "notifies"?: "inbox" | "nothing", "readReceipts"?: "ask" | "never", "weekStartsOn"?: "monday" | "sunday" | "saturday" }`. The answer also has `company: { name, forwarding, allowsAppPasswords, peopleReleaseMail }`.
- `GET /mail/notifications/key` → `{ publicKey }` for the Push API of a browser; `POST /mail/notifications/subscribe` `{ "endpoint", "p256dh", "auth" }`, `POST /mail/notifications/unsubscribe` `{ "endpoint" }`. New mail in the inbox is announced with sender and subject, encrypted for that browser (RFC 8291). At most 20 browsers a person.

### Mail apps

Outlook, Apple Mail, Thunderbird and other mail apps sign in to IMAP and SMTP with the address of the mailbox (or one of its aliases) as user name and an **app password**, never with the password of the dashboard. An app password opens every mailbox its person is a member of, with the permission they have there.

- `GET /mail/app-passwords` → `{ items: [{ id, name, createdAt, lastUsedAt }], next_cursor: null }`. `lastUsedAt` is at most 5 minutes behind.
- `POST /mail/app-passwords` `{ "name" }` (1 to 100 characters: the app or device it is for) → `201` with `Location` and the same members plus `password`, shown once. Blanks, dashes and case do not matter when it is typed. At most 20 a person (`409`, `reason: "too_many_app_passwords"`). An access token cannot make one (`403`, `reason: "sign_in_required"`): it would turn minutes of access into lasting access.
- `DELETE /mail/app-passwords/{passwordId}` → `204`. Apps signed in with it are disconnected within 30 seconds.
- `GET /mail/mailboxes/{id}/client-settings` → `{ address, userName, imap: { host, port, security: "tls" } | null, smtp: { host, port, security: "tls" } }`: what to type into an app that does not find the servers itself. `imap` is `null` when IMAP is turned off.
- `GET /mail/mailboxes/{id}/apple-profile` → a configuration profile (`application/x-apple-aspen-config`) that sets the mailbox up on an iPhone, iPad or Mac, with calendars and contacts when the server has a public `https` address; the device asks for the app password. It is signed with the certificate of the server unless that is self-signed. `409` with `reason: "imap_disabled"` when IMAP is turned off.
- Both answer `409` with `reason: "no_mail_host"` while the server has no public name (`MailClients:Hostname`, else `Hostname`).

### Importing mail

Copies the mail of another account, or of files, into the mailbox (decision 130). Reading needs the permission `read`, everything else `send`. The server does the work: a client starts an import and shows its progress.

- `GET /imports` → `{ items: [import], next_cursor: null }`, newest first (the last 50), and `GET /imports/{importId}`:

```json
{ "id": "...", "source": "imap" | "microsoft" | "file", "name": "lan@example.com",
  "state": "pending" | "running" | "paused" | "completed" | "failed" | "cancelled", "problem": "unreachable" | null, "nextTryAt": null,
  "folders": [ { "name": "Work", "role": null, "folder": "Work", "total": 120, "copied": 80, "skipped": 3, "isDone": false } ],
  "totalMessages": 120, "copiedMessages": 80, "skippedMessages": 3, "notCopied": { "leftOut": 0, "tooLarge": 1, "unreadable": 0 },
  "createdAt": "...", "finishedAt": null, "upload": { "file": "Work.mbox", "size": 1000, "nextOffset": 500 } | null }
```

  A folder goes into the standard folder `role` or into the folder named `folder`. `skippedMessages` were in the mailbox already, were deleted in the old account, or are those of `notCopied` in an account. `leftOut` counts messages of files that were spam, trash or chats. `totalMessages` is `null` while it is not known, and for files.
- `problem` is one of `address_refused`, `unreachable`, `not_secure`, `sign_in_refused`, `interrupted`, `server_problem`, `mailbox_full`, `mailbox_closed`, `not_continued`. With the state `pending` it is the last problem of an import that tries again at `nextTryAt`.
- `POST /imports` → `201` with `Location` and the import. At most 3 unfinished ones in a mailbox (`409`, `reason: "too_many_imports"`); `409` with `reason: "import_disabled"` when the server does not import.
  - `{ "source": "imap", "host", "port"?, "security"?: "tls" | "starttls", "userName", "password" }` (default: `tls` on 993). The server signs in at once, which can take up to 45 seconds: when that fails the answer is `409` with the problem as `reason` and nothing is stored. After too many refused passwords it is `429`.
  - `{ "source": "file", "name"? }` for files, see below.
- `POST /imports/microsoft` `{ "returnTo"?, "importId"? }` → `{ authorizationUrl }` and a cookie for 10 minutes: send the browser there. It comes back to the page `returnTo` (a path of this server, default `/mail/`) with `?import=<id>`, or with `?importError=` and `expired`, `declined`, `refused`, `unavailable`, `not_possible`, a problem or a `reason` of this section. With `importId` that import runs again; it must be the same account (`another_account`). Needs a signed-in session, not an access token.
- `POST /imports/{importId}/pause`, `/resume` and `/cancel` → the import. A paused one is closed after 7 days. Files cannot be paused. `409` with `reason: "import_state"` when the state does not allow it.
- `POST /imports/{importId}/run-again` `{ "password" }` copies what arrived since a finished import of an account. Microsoft accounts sign in again instead (`microsoft_sign_in_needed`); files need a new import (`not_repeatable`).

**Files.** An mbox file holds many messages, an eml file one. Unpack archives in the client and send each file in them. `PUT /imports/{importId}/content?file=&folder=&size=&offset=` takes one part of a file as the body: `size` is the length of the whole file, and the part is exactly `partBytes` (from [Capabilities](#capabilities)) long, or what is left of the file. Begin with `offset=0`; the answer is the import, and the next part starts at its `upload.nextOffset`, which is **not** always the end of the part before: a message cut in two is sent again whole. The file is done when `nextOffset` equals `size`. One part at a time.

- Messages go where their Gmail labels say, else into `folder`, else into a folder named like the mbox file, else into `Imported`.
- `409` with `reason`: `wrong_offset` (go on at `nextOffset`), `no_mail_in_file`, `mailbox_full` (send the part again when there is room), `import_changed` (read the import and go on from there).
- `POST /imports/{importId}/finish` ends the import; `409` with `reason: "upload_unfinished"` and `nextOffset` while the last file is incomplete. Without a new part for 24 hours the import is closed, and what was copied stays.

### Following changes

- `GET /changes?since=&limit=` (`limit` 1 to 1,000, default 500) → `{ nextSince, hasMore, needsResync, folders, messages: [MessageSummary], removals: [{ messageId, folderId, wasMoved, changeSequence }] }`: what changed after `since`, a `nextSince` of an earlier answer or 0. `folders` is always the whole list. Ask again while `hasMore`. With `needsResync` the server no longer knows what was removed since then: read the lists again and go on from `nextSince`.
- `GET /api/v1/mail/events` → a stream of server-sent events (`text/event-stream`) for all mailboxes of the person. It begins with `event: mailboxes`, which comes again when the list of mailboxes changes; `event: changed` names the mailboxes with something new. Both carry `data: { "mailboxes": [{ "id", "changeSequence" }] }`: fetch the changes when the number is higher than the one you have. Nothing about the mail itself is in the stream. A comment every 20 seconds shows that the connection lives. The stream ends when the person may no longer read, an access token included: get a new one and connect again. At most 20 streams for each person (`429`).

## AI access (**addition**)

A person lets an AI work with their mail through the Model Context Protocol (MCP) at `POST /mcp` (decisions 131 and 132; [ai-agents.md](ai-agents.md) is the guide for people). Each connection belongs to one person, names the mailboxes it may use and says what it may do. It never does more than the person may do themselves, and never deletes for good, changes settings, members or app passwords, whatever a message says.

### Connections

These paths start with `/mail`. Making and changing a connection needs a signed-in session (`403`, `reason: "sign_in_required"` with an access token), so an app or an AI cannot widen its own rights.

- `GET /agents` → `{ items: [connection], next_cursor: null }`: `{ id, name, mailboxIds, canDraft, canOrganize, sending, recipients, allowedRecipients, dailySendLimit, sentToday, client, createdAt, lastUsedAt }`. `client` is `null` for a key, else the application that signed in: `{ id, name, host, isVerified }`. Only a verified one proved that it is `host`; the name of any other is what it calls itself.
- `POST /agents` → `201` with the connection and its `key`, which is shown once. `PATCH /agents/{agentId}` changes the members it names. `DELETE /agents/{agentId}` → `204` ends the connection at once, a call in progress included.
  - `name` (1 to 100 characters) and `mailboxIds` (1 to 50 of the person's own) are required to create.
  - `canDraft` and `canOrganize` (move, mark, trash) are `false` unless set. Every connection can read.
  - `sending`: `never` (default), `with_approval` (the message waits until a person sends it) or `direct`.
  - `recipients`: whom it may write to. `known_contacts` (default: people the mailbox has written to before, and its own addresses), `list` (`allowedRecipients`: 1 to 100 addresses or domains such as `@example.com`; it may be empty with the other two) or `anyone`.
  - `dailySendLimit`: 1 to 1,000 messages a day, default 20. Messages that wait for approval count.
  - `409` with `reason`: `too_many_agents` (50 for each person) or `ai_access_disabled`.
- `GET /agent-activity?agentId=&limit=` (1 to 200, default 50) → what the connections did, newest first: `{ items: [{ id, agentId, mailboxId, at, action, detail, refused }], next_cursor: null }`. `action` is the tool; `detail` can hold search words, subjects, recipients and file names, never the text of a message. Kept for `Mail:ActivityDays`.

### Messages waiting for approval

These paths start with `/mail/mailboxes/{id}`. The message is a draft in the mailbox. A person can edit it first: it goes on waiting under its new draft id. Deleting the draft ends the request.

- `GET /approvals` → `{ items: [{ id, draftId, requestedAt, connection: { id, name }, draft: MessageSummary }], next_cursor: null }`.
- `POST /approvals/{approvalId}/send` `{ "draftId" }` sends the draft the person looked at; the answer is that of `POST /send`. `409` with `reason: "draft_changed"` when it is not that draft any more, `already_decided` when somebody else was faster. When the message cannot be sent it goes on waiting.
- `POST /approvals/{approvalId}/discard` → `204`; the draft is deleted.

### Signing in from an application

OAuth 2.1 as the MCP specification asks for it, for public clients with PKCE (`S256`). It needs `Dashboard:PublicUrl`; without it, or with `Mcp:Enabled` false, these paths are `404`. Errors of `/oauth/token`, `/oauth/register` and `/oauth/revoke` are `{ error, error_description }` with status 400.

- `GET /.well-known/oauth-protected-resource`, `GET /.well-known/oauth-protected-resource/mcp` and `GET /.well-known/oauth-authorization-server` describe the server. A `401` of `/mcp` names the second in `WWW-Authenticate`.
- `GET /oauth/authorize` sends the browser to the webmail (`/mail/connect-ai`), which asks the person. A question with an unknown application or return address never goes back to that address.
- `POST /oauth/token` with `authorization_code` (a code works once, within 5 minutes) or `refresh_token`. An access token lasts an hour. A refresh token is replaced each time it is used. Using a replaced one again within a minute gives the same answer, for one that got lost; later it ends the connection, because somebody else may have it. A connection that is not used for 90 days ends.
- `POST /oauth/register` registers an application (`Mcp:AllowRegistration`; at most 100 an hour from one address). An application can also be named by the https address of its client metadata document, which needs no registration.
- `POST /oauth/revoke`: an access token stops, a refresh token ends the connection.
- `GET /mail/agent-consent?<the query of /oauth/authorize>` → `{ client, returnsTo, mailboxes: [{ id, address, displayName, permission }] }`, and `POST` the same address with `{ "decision": "allow", "grant": { ...the members of POST /agents } }` or `{ "decision": "deny" }` → `{ redirectTo }`. Both need a signed-in session. A question that cannot be answered is `400` with `reason`: `unknown_client`, `client_unavailable`, `unknown_return_address` or `invalid_request`.

## Linked servers (**addition**)

A server without a public address, at home or on a laptop, can receive and send mail through this one, its gateway (decision 133; [operations.md](operations.md#gateway-for-servers-without-a-public-address)). With `Gateway:Enabled` false the paths of the servers and the link requests are `404`; links that exist are still listed and can be removed.

### For the person who links a server

These paths start with `/mail` and belong to the signed-in person. Looking at a request, approving it and turning it down need a session (`403`, `reason: "sign_in_required"` with an access token).

- `GET /link-requests/{code}` → `{ code, name, askedFrom, createdAt, expiresAt, ownDomains }`: the server that shows this code. `askedFrom` is the network address it asked from. `ownDomains` are the verified domains of the tenant, for a `tenant` user only; everybody else gets an empty list and cannot approve. Codes look like `BCDF-GHJK`; case and the dash do not matter. `404` after 10 minutes.
- `DELETE /link-requests/{code}` → `204` turns the request down.
- `POST /linked-servers` `{ "code", "address" }` → `201` with the linked server. The address is on one of `ownDomains`. `409` with `reason`: `request_expired`, `address_taken` (in use) or `too_many_servers` (`Gateway:MaxServersPerPerson`).
- `GET /linked-servers` → `{ items: [{ id, name, domain, addresses, waitingMessages, waitingBytes, sentToday, createdAt, lastConnectedAt }], next_cursor: null }`.
- `DELETE /linked-servers/{serverId}` → `204` ends the link at once. Mail that still waited goes back to its senders.

Administrators see and remove the servers of everybody with `GET /admin/linked-servers` and `DELETE /admin/linked-servers/{serverId}`.

### For the server itself

`mta connect` and the server it starts use these; a client of your own can as well. The server makes the secret (`egml_`, 8 characters, `_`, 43 characters) and keeps it. Only its SHA-256 digest is sent when it asks, and from then on the secret itself is the bearer token. `401` means that nobody approved the link, or that it was ended.

- `POST /gateway/link-requests` `{ "name", "secretDigest" }` (no sign-in; the digest as 64 hexadecimal digits) → `201` `{ code, approvalUrl, expiresAt }`. At most 30 an hour from one address. `409` with `reason: "secret_in_use"` for a digest that was used before.
- `GET /gateway/link` → `202` `{ "status": "waiting" }` until somebody approves, then `200` `{ id, name, domain, addresses, submissionHost, submissionPort }`. `DELETE` → `204` ends the link.
- `PUT /gateway/link/addresses` `{ "addresses" }` → `{ addresses, taken }`: which addresses of its own domain the server has mailboxes for (at most 1,000). `taken` are the ones a mailbox or another server here has.
- `GET /gateway/mail?wait=` (0 to 50 seconds) → the oldest waiting message as `application/octet-stream`, or `204` when none came in time. The body is one line of JSON, `{ id, recipient, sender, receivedAt, isSpam, verdict }`, a line feed, and the message as it arrived.
- `POST /gateway/mail/{messageId}/outcome` `{ "outcome": "stored" | "later" | "undeliverable", "reason"? }` → `204`. After `stored` the gateway deletes its copy; `later` offers the message again after 1, 5, 15 and then every 60 minutes; `undeliverable` returns it to its sender. A message without an outcome is offered again with the same `id`, so store each `id` once. `409` with `reason: "not_fetched"` when the message was handed out again meanwhile.
- **Sending** is SMTP submission to `submissionHost`, with TLS from the first byte: the user name is the `id` of the link, the password its secret. The envelope sender and `From` must be addresses of the server.

## Statistics (`read` scope)

`GET /stats?from=&to=&granularity=hour|day&domain=` → **(addition)** `{ granularity, rows: [...] }` with rows `{ period, sendingDomain, recipientDomain, accepted, delivered, deferred, hardBounce, softBounce, expired, complained, rejected, suppressed }` per period start, sending domain and recipient domain bucket. Defaults: `to` now, `from` 24 h (hour) or 30 days (day) earlier; at most 35 days at hour granularity and 800 days at day granularity; more than 50,000 rows is `400 validation_failed` (narrow the range or filter by `domain`). `GET /stats/recent-events?limit=` (1 to 1000, default 50) → the content-free ring, newest first: `[ { at, type, recipientDomain, tenantId, code? } ]`. Available on every backend and in both history modes.

## Storage in use (**addition**)

What the mail of a tenant takes (decision 123), for showing it to people and for billing. All sizes are bytes of content; database indexes and copies in backups are not in them.

```json
{ "mailboxCount": 12, "messageCount": 48210, "mailboxBytes": 7340032000, "inboundBytes": 1048576, "historyBytes": 20971520, "totalBytes": 7362052096 }
```

- **The figures.** `mailboxBytes`: mail kept in mailboxes, each copy counted with its full size. `inboundBytes`: received mail kept by the routes of the domains. `historyBytes`: content of sent messages kept for the message history. `mailboxCount` and the bytes include deleted mailboxes until they are deleted for good, 30 days later.
- `GET /usage` (scope `read`) → `{ quotaBytes, …the figures, domains: [{ domainId, domain, …the figures }] }`. The figures of mailboxes and received mail are those of this moment; `historyBytes` is counted once an hour. Content that belongs to a domain which has been deleted has `domain: null`.
- `GET /usage/mailboxes?domainId=&limit=&cursor=` (scope `mailboxes`; `limit` 1 to 200, default 50) → `{ items: [{ mailboxId, externalId, domainId, address, status, quotaBytes, usedBytes, messageCount }], next_cursor }`; `quotaBytes` is the server's default when the mailbox sets none.
- `GET /usage/daily?by=&from=&to=&limit=&cursor=` (scope `read`; `limit` 1 to 1000, default 200) → `{ items: [{ day, tenantId, tenantExternalId, domainId, domain, mailboxId, mailboxExternalId, …the figures }], next_cursor }`: the totals at the end of each day (UTC), oldest first. `by` is `tenant`, `domain` (default) or `mailbox`; the ids of a finer level are `null`, and the rows by mailbox hold no received mail and no history. `from` and `to` are days such as `2026-10-12`; the default is the last 30 days. A day appears within minutes after it ends. After a longer stop of the server only the last missed day is saved, with the figures of the moment it starts again: carry the day before forward for the others. Days are kept for `Retention:UsageDays`.
- `GET /admin/usage?limit=&cursor=` (administrators, or an admin key with the scope `usage`) → `{ items: [{ tenantId, externalId, name, quotaBytes, …the figures }], next_cursor }` for every tenant. `GET /admin/usage/daily?tenantId=&by=&from=&to=&limit=&cursor=` is the same as above for every tenant or for one; `by` is `tenant` when left out.

## Settings

- **(addition)** `GET /settings` (scope `read`) and `PUT /settings` (a signed-in user or an admin acting on a tenant; API keys cannot change settings) for the tenant: `{ items: [{ key, value, type: "string"|"number"|"boolean"|"enum", options?, description, locked, requiresRestart }] }`; `PUT` takes `{ "values": { "key": value } }` and returns the same shape; an invalid or locked key fails the whole update with `validation_failed` and `field` = the key. Tenant settings: `Content:StoreAttachments` (boolean; locked when the operator has not allowed attachment storage; until a tenant sets it the global default `Content:StoreAttachments` applies, and a tenant that sets it to false overrides a global true; SMTP submissions follow the same tenant setting and have no per-send flag), `Webhooks:AllowedNetworks` (string, administrators only: locked for tenant users), `Smtp:MaxRecipients` (read-only).
- **(addition)** `GET/PUT /admin/settings` for the global settings with the same shapes: `History:Mode`, `Retention:MetadataDays`, `Webhooks:OutboxRetentionDays`, `Webhooks:AttemptLogDays`, `Stats:HourlyRetentionDays`, `Stats:DailyRetentionDays`, `Retention:UsageDays`, `Content:RetentionDays` (6 to 30), `Content:StoreAttachments`, `Content:AllowAttachmentStorage`, `Queue:MaxLifetimeDays`, and the deployment-only `Smtp:MaxMessageSize`, `Smtp:MaxRecipients`, `Sqlite:SyncMode`. A value is `locked: true` when it is deployment-only or the deployment configuration (environment, mounted files, command line) sets its key (decision N). Retention values accept `0` (keep forever, decision 28) except `Content:RetentionDays`. Values are stored in the config store (the stored-settings layer, decision N layer 4) and are applied **at the next start**: every global setting is returned with `requiresRestart: true`, and none is applied live (a change of `History:Mode` or a retention value reopens the storage options at the next start). The per-tenant settings `Sending:PerHour`, `Sending:PerDay` and `Webhooks:AllowedNetworks` are live (used within 30 seconds).

## Admin (role `admin`)

- `GET/POST /admin/tenants`, `PATCH /admin/tenants/{id}`: **(addition)** tenant `{ id, name, slug, status: "active"|"suspended", externalId, createdAt, storeAttachments, quotaBytes }`; `POST { name, externalId?, quotaBytes? }` creates an active tenant with a unique slug; `PATCH { name?, status?, externalId?, quotaBytes? }` (`null` clears the external id or the quota). Suspending stops the tenant's keys, sessions and sending at once. **(addition, decision 120)** `externalId` is the id of the customer in the system that provisions it (1 to 200 characters, unique; taken is `409` with `reason: "external_id_exists"` and the `id` of the tenant that has it). Names are unique among the tenants without one. `GET /admin/tenants/by-external-id/{externalId}` finds a tenant; `PUT /admin/tenants/by-external-id/{externalId}` `{ name, status?, quotaBytes? }` creates it (`201`) or brings it in step (`200`), so it can be repeated safely; without `status` or `quotaBytes` an existing tenant keeps its own. **(addition, decision 123)** `quotaBytes` (1 MiB to 1 PiB, or `null` for no limit) is what the mail in all mailboxes of the tenant may take together; each mailbox keeps its own quota besides (see [the operations guide](operations.md#mailboxes)). Encode the id in the path (`shop/7` is `shop%2F7`).
- `GET /admin/status` → **(addition)** `{ version, backend, historyMode, uptimeSeconds, queue: { depth, deferred, oldestDueAt }, storage: { healthy, detail, warnings }, certificates: [{ subject, notAfter, source }], pressure?, switch: { state } }`. `pressure` is advisory only (decision C) and present when the backend measures it, with `advisory` and the fields of that backend; the other backend's fields are left out. SQLite (decision 108): `writerQueueDepth`, `writerQueueOverThresholdSeconds`, `commitP99Ms` and the thresholds they are judged against, `queueDepthThreshold`, `queueThresholdSeconds`, `commitP99ThresholdMs`. PostgreSQL (decision 109), the runtime connection pool of this process: `poolPendingRequests` (callers waiting now), `poolConnectionsInUse`, `poolMaxSize`, `poolWaitingPercent` (share of the samples in the window that found a caller waiting), `poolSamples`, `poolTimeouts` (requests that timed out waiting, in the window), `poolWindowSeconds`, `poolWaitingPercentThreshold`. The in-memory backend reports none.
- `GET /admin/certificates` → `[ { id, name, subject, issuer, san, notBefore, notAfter, source: "acme"|"upload"|"self_signed", active, thumbprint } ]`. `POST /admin/certificates` uploads `{ certificatePem, privateKeyPem }` (leaf first, chain allowed, unencrypted key) or `{ pfxBase64, pfxPassword }` (`201`); the key must belong to the certificate, which must be currently valid and name its hosts in a subject alternative name, and an RSA key needs 2048 bits or more; the private key is stored protected; the same certificate twice is `409`; an upload deactivates the first-run self-signed certificate. `POST /admin/certificates/acme` `{ "domains": [...] }` (1 to 10 names, `*.` wildcards allowed) starts an order in the background (`202` `{ status: "pending", message }`; `409` while one runs; `503 not_ready` when ACME is not configured). **(addition)** `GET /admin/certificates/acme` lists the renewal state (`certificateName, status, lastAttemptAt, nextAttemptAt, failures, lastError`); certificates requested this way are renewed with the configured one.
- `POST /admin/maintenance/run` starts the storage maintenance in the background (`202` `{ status: "started"|"running" }`); **(addition)** `GET /admin/maintenance` → `{ running, startedAt, finishedAt, error, reports: [{ job, durationMs, rowsAffected, detail }] }`.
- **(addition)** VERP keys (decision 111): `GET /admin/verp-keys` → `[ { keyId, state: "signing"|"pending"|"replaced"|"retired", createdAt, activatesAt, retiredAt } ]` (never the key material; `replaced`: a newer key signs and this one is retired an hour after it took over; the first key of an installation shows `activatesAt` `1970-01-01T00:00:00Z`). `POST /admin/verp-keys/rotate` `{ "oldKeys": "revoke"|"retire" }` (`{}` means `revoke`) rotates at once, for a leaked key: a new key with an id no kept key holds signs from now on, a key waiting to sign is deleted, and the other keys are deleted (`revoke`: they verify nothing more, so a leaked key stops working, and bounces, complaints and SRS bounces to addresses they signed are refused from then on) or retired (`retire`: they still verify what they signed until it expires). → `200 { keyId, signsFrom, retiredKeyIds, deletedKeyIds, otherReplicasBy }`: this process signs with the new key at once, other replicas on the same database by `otherReplicasBy` (their next reload, at most 10 minutes; until then they still accept the old keys, sign with the old key and refuse bounces to the new one; restart them to apply it sooner). `409 conflict` while a backend switch holds the store (anything but an active store or a draining source), while another replica changes the keys, or when `retire` finds no free key id; `503 not_ready` in a process that does not run the keys.
- Backend switch (decision 14, design §4.6), never automatic: `POST /admin/storage/switch/preflight` `{ "to": "postgres"|"sqlite", "target": {...}, "include": ["queue","history"], "mode": "drain"|"quiesce" }`, `POST .../start` (adds `exportPassphrase`, at least 12 characters, and `confirmation`, the phrase `switch to <postgres|sqlite>`), `GET /admin/storage/switch` (state, progress, report; states: `none`, `draining`, `quiescing`, `fenced`, `exporting`, `importing`, `verifying`, `verified`, `confirmed`, `active`, `finalized`, `rolled_back`, `failed`; `orchestratorManaged` is known from the start, `cutoverPatch` is created by `activate` with `kind` `patch` or `bootstrap`), `POST .../confirm`, `.../activate`, `.../rollback`, `.../finalize`. The same engine does the work of `mta migrate-storage` ([components/switch.md](components/switch.md)). Without a configured target status reads `{ state: "none", available: false }` and every operation answers `503 not_ready`. While a switch drains, quiesces or fences the instance, mail submission answers `503` with `Retry-After` and the dashboard shows a banner. The shapes of the request and of the responses (`PreflightReport`, `SwitchStatus`) are those of [components/dashboard.md](components/dashboard.md) item 13; a step in the wrong state is `409 conflict`.

### Admin keys (role `admin`, **addition**)

`GET/POST /admin/api-keys`, `DELETE /admin/api-keys/{id}`: keys for a platform that provisions tenants (see [Authentication](#authentication)). Only a signed-in administrator reaches them, never a key. Create takes `{ name, scopes }` (`tenants`, `users`, `usage` and the scopes of a tenant key) and returns the key once as `key`; object `{ id, name, prefix, scopes, createdAt, lastUsedAt, key? }`; `DELETE` revokes at once, and revoked keys are no longer listed. At most 100 active keys. Creating and revoking one writes a log line.

### Relay routes and TLS policies (role `admin`, **addition**)

Both are server-wide records of the config store (no tenant: a relay changes the sending IP, SPF and bounce path of every tenant whose recipients it carries, and a TLS level applies to a destination whoever sends to it), so only the admin role reaches them. A tenant user, an API key or an anonymous caller gets `403 forbidden` or `401 unauthorized`; a session needs the CSRF token for every change. Every successful change writes one structured log line (who, what, never a secret); the API has no audit table. The delivery engine of the process that served the request reloads both lists at once; other replicas, and a process whose notification was lost, pick the change up within the engine's refresh interval (30 s). A change applies to the next delivery attempt, which includes the retries of mail that is already queued. The records are part of the config part of a backend-switch bundle. `PATCH` reads the record, merges the request and writes it back, so two administrators changing one record at the same moment get last-write-wins on the whole record, not a field-wise merge.

**Relay routes** (design §7.2), `/admin/relay-routes`:

- `GET /admin/relay-routes` (bare array, by priority then name), `POST` (`201`), `GET /admin/relay-routes/{id}`, `PATCH` (any subset of the create members), `DELETE` (`204`). An unknown id is `404 not_found`.
- Object: `{ id, name, host, port, tlsMode, userName | null, hasPassword, priority, enabled, domains: [..], sendingDomains: [..], warnings: [..] }`. **The password is write-only**: it is accepted in `password` (create, `PATCH`), encrypted with the server's key ring before it is stored, and never returned or logged; `hasPassword` says whether one is stored. `warnings` are advice computed from the record and the other list (a certificate that is not validated while credentials are set, plaintext, a `*` route, a `*.suffix` entry without the bare domain, an overlapping `encrypt` or `verify` TLS policy that does not apply to the relay hop). The answer to a create, and to a `PATCH` that changes the host, also says when the host name resolves to a loopback or reserved address, which the engine refuses unless `Delivery:AllowPrivateMxAddresses` is on (lists never query DNS).
- Create `{ name, host, port?, tlsMode?, userName?, password?, priority?, enabled?, domains, sendingDomains? }`: `name` 1 to 64 of `A-Za-z0-9._-` starting with a letter or digit, unique ignoring case, not `direct` (the name of direct delivery; the name is recorded as the `route` of every delivery that used the relay); `host` a host name (lower-cased, A-label, no trailing dot). **IP addresses are refused** (also `127.1`, `1`, `[::1]`): the delivery engine resolves the relay host in DNS, so an address would save and never carry mail; `port` 1 to 65535 (default 587, 465 for `implicit`); `tlsMode` `none`, `starttls`, `required`, `verify` (default) or `implicit`; `priority` 0 to 1000, default 100, lower numbers are tried first, after direct delivery; `enabled` default true; `domains` 1 to 100 recipient-domain patterns (exact name, `*.suffix`, or `*`; normalized, repeated entries kept once). **`*.suffix` matches every subdomain at any depth and does not match `suffix` itself**: list `example.com` as well as `*.example.com` to cover both (the response warns when the bare domain is missing). **A relay is opt-in per domain**: a route is only used for the domains it lists, so an empty list is refused. `sendingDomains` (default empty, up to 100 exact names) makes the relay the way out for the mail of those sending domains: their mail to the listed `domains` leaves **only** through such relays, by priority, and waits when none answers; it is never delivered directly, and no other mail uses the relay. At most 50 routes.
- `userName` and `password` go together (a password needs a user name and the other way round); credentials are refused with `tlsMode: none` (the password would be sent in plaintext; the client also refuses to authenticate without TLS). A `PATCH` that changes `userName` must send the new `password` (the stored one belongs to the old user); so must one that changes `host`, `port` or `tlsMode` of a route that keeps its login (`400` on `password`), so that a stored secret is never sent somewhere an administrator did not choose for it; one that only sends `password` replaces it (an empty string means none given); `removeCredentials: true` deletes both (it cannot be combined with `userName` or `password`); a `PATCH` that makes the mode `none` on a route with credentials is refused.
- TLS modes: `none` no TLS; `starttls` STARTTLS when offered, any certificate, plaintext otherwise; `required` STARTTLS required, certificate **not** validated (encryption only); `verify` STARTTLS required, chain and host name validated; `implicit` TLS from the first byte (port 465), chain and host name validated. Use `verify` or `implicit` whenever there is a password.
- How the chain works (design §7.2): direct MX delivery first, then the enabled relays whose `domains` match, by `priority`. The next route is tried after a connect timeout or refusal; a 4xx, a TLS failure or a dropped connection retries the same route later; a 5xx is final and never rerouted, with one exception: a relay that refuses the login (rotated or mistyped password) is a configuration problem, not a verdict on the mail, so it is retried later (`454 4.7.0`, the message waits) instead of bounced. Each route has a circuit breaker with a cooldown; direct delivery is still tried when no other route is left. **TLS policies, MTA-STS and DANE belong to direct delivery and do not apply to the hop to a relay**: mail sent through a relay is only as protected as that connection and the relay's own onward delivery (a relay response carries a warning when an `encrypt` or `verify` policy overlaps its domains). Every delivery records the route that carried it (`route` in `/messages/{id}/events`).

**TLS policies** (design §7.3), `/admin/tls-policies`:

- `GET` (bare array, ordered by pattern), `POST` (`201`), `GET /{id}`, `PATCH`, `DELETE` (`204`).
- Object `{ id, domainPattern, level, warnings: [..] }`; create `{ domainPattern, level, acknowledgeInsecure? }`. **Level `none` for the pattern `*` is refused** (`400` on `acknowledgeInsecure`) unless the body says `acknowledgeInsecure: true`, because it switches TLS, MTA-STS and DANE off for every destination (also when a `PATCH` makes an existing policy that); creating or updating any policy to `none` is logged at warning level. `domainPattern` is a recipient domain, `*.suffix` or `*` (normalized as above, unique: a second policy for the same pattern, or moving one onto a taken pattern, is `400` on `domainPattern`); the most specific pattern wins (exact name, then the longest `*.suffix`, then `*`); `*.suffix` covers subdomains at any depth and not `suffix` itself (the response warns when no policy for the bare domain exists); `level` is `none`, `may`, `encrypt` or `verify`. At most 500 policies. A destination without a policy gets `may`.
- Levels: `none` never uses TLS; `may` uses STARTTLS when offered, accepts any certificate and falls back to plaintext; `encrypt` requires TLS and does not validate the certificate; `verify` requires TLS and a valid certificate for the MX host name. With `encrypt` and `verify` a server that cannot do TLS is retried later and the mail finally expires; nothing is sent in plaintext.
- **Interplay with MTA-STS and DANE** ([components/tls.md](components/tls.md)): level `none` switches TLS off and **MTA-STS and DANE are not consulted** (an explicit operator override: mail can go in plaintext even where the destination publishes an enforcing policy; the response carries a warning). For every other level a usable, DNSSEC-validated DANE policy of the MX always wins, MTA-STS is ignored for that MX, and a DANE failure is never overridden by MTA-STS (the MX is skipped and the mail deferred). Without DANE, an MTA-STS `enforce` policy requires an allowed MX, TLS and a valid certificate whatever the level; in `testing` mode the level is the floor (`encrypt` still requires TLS, `verify` still validates). The level decides only the destinations that publish neither, so `may`, `encrypt` and `verify` can only make a destination stricter than what it publishes, never weaker. DANE needs `Dns:TrustAuthenticatedData` behind a validating resolver; without it only MTA-STS and the level apply.

## Dashboard users (role `admin`; **addition**)

Accounts that sign in to the dashboard (`POST /session`) are managed while the server runs. Only a signed-in administrator, or an admin key with the `users` scope, reaches `/admin/users*` (a tenant user and any other API key get `403 forbidden`, no credentials `401`; cookie mutations need the CSRF token as everywhere). User names are 1 to 256 characters without control characters, compared and stored in lower case (a name taken in any case is `400 validation_failed` on `userName`). A password has 10 to 1,024 characters (that is all the policy checks; there is no composition rule and no expiry). The user object never carries a password hash:

```json
{ "id": "…", "userName": "jane", "role": "admin" | "tenant" | "member", "tenantId": "…" | null, "enabled": true, "externalId": "…" | null, "createdAt": "…", "externalLogins": [{ "provider": "…", "subject": "…" }], "password": "…" }
```

`password` is present only in the response of the call that **generated** one (create or reset without a `password`), and only there; a password the caller chose is never echoed, and no read returns either.

- `GET /admin/users?tenantId=&externalId=` → a bare array ordered by `userName`. `GET /admin/users/{id}` → the user (`404` for an unknown id) with `externalLogins`, which only this answer has.
- **Admin keys** see and manage the users of tenants only: an administrator's account is not listed and is `404 not_found`, and giving someone the `admin` role is `403 forbidden`.
- **External ids (addition, decision 120):** `externalId` (1 to 200 characters, unique in its tenant) is the user's id in the system that provisions them; taken is `409` with `reason: "external_id_exists"` and the `id` of the user who has it. An administrator has none.
- **External logins (addition, decision 121):** `PUT /admin/users/{id}/external-logins/{provider}` `{ "subject" }` → `{ provider, subject }` links the account to the person's id (`sub`) at a sign-in provider, replacing the earlier link to that provider; `DELETE` → `204` removes it. `provider` is 1 to 40 of `a-z0-9-`, `subject` 1 to 255 characters. A subject linked to somebody else is `409` with `reason: "external_login_exists"`. Links are made only here, never from an e-mail address.
- `POST /admin/users` `{ "userName", "role": "admin"|"tenant"|"member", "tenantId"?, "externalId"?, "password"? }` → `201` with `Location`. A `tenant` or `member` user needs `tenantId` of an existing, **active** tenant; an `admin` must not have one. Without `password` the server generates a random one (144 bits) and returns it once.
- **Access tokens (addition, decision 126):** `POST /admin/users/{id}/access-tokens` `{ "expiresInSeconds"? }` (60 to 3600, default 900; the body may be left out) → `201` `{ "token", "expiresAt" }`, shown once: a token for [`/mail/*`](#mail-addition) as that person. Fetch a new one when it ends. `409` with `reason` `user_is_admin`, `user_disabled` or `tenant_disabled` when the person has no mail to open. `DELETE` on the same path → `204` ends all of them at once. A password reset does not end them.
- **App passwords (addition, decision 129):** `GET`, `POST` and `DELETE /admin/users/{id}/app-passwords[/{passwordId}]` do for that person what [`/mail/app-passwords`](#mail-apps) does for oneself, with the same answers; `409` with `reason: "user_is_admin"`, `user_disabled` or `tenant_disabled` when the person has no mail to open. An app password lasts until it is deleted: a password reset does not end it.
- `PATCH /admin/users/{id}` `{ "enabled"?, "role"?, "tenantId"?, "externalId"? }` (at least one; `externalId: null` clears it). Making an administrator a `tenant` or `member` user needs a `tenantId` (an active tenant); making a user an `admin` clears the tenant and the external id (sending a `tenantId` with `role: "admin"` is `400`). **The user's sessions end in the same write** when the request disables the user or names a `role` or a `tenantId` (enabling does not restore them; the dashboard sends only what changed). A user who leaves a tenant also loses their mailboxes, app passwords, access tokens, connected AI agents and external logins. The write reads the stored row and changes only the members the request names, so a concurrent change to another member is neither undone nor lost; a role change that cannot be applied to the row as it is by then (a tenant user without a tenant) changes nothing and is `409 conflict`. A disabled user cannot sign in, and every request of an existing session rechecks that the user is enabled.
- `DELETE /admin/users/{id}` → `204`; the user's sessions are deleted with the row.
- `POST /admin/users/{id}/reset-password` `{ "password"? }` (an empty object is fine) → the user, with `password` when generated. All sessions of the user end. An administrator resetting **their own** password this way is `409 conflict` (use `/me/password`, which keeps the session).
- **Last administrator.** A change that would leave no enabled administrator (disabling, demoting or deleting the only one) is refused with `409 conflict` and `reason: "last_admin"`, whoever asks (including that administrator, which keeps anyone from locking the installation out by accident). The check and the write are one atomic storage operation, so two administrators removing each other at the same moment cannot both succeed, on either backend. A disabled administrator does not count. With two enabled administrators an administrator may disable, demote or delete themself (their session then ends).
- `POST /me/password` `{ "currentPassword", "newPassword" }` → `204`. Session callers only (an API key is `403 forbidden`). The current password is verified under the same failed-attempt throttle as sign-in and SMTP AUTH (the client address and `user:<name>` keys): a wrong one is `400 validation_failed` on `currentPassword` and counts as a failure, and a locked-out caller gets `429 rate_limited` with `Retry-After` even with the right password. The new password must differ from the current one. The change applies only to the password that was verified: if an administrator reset it in between, the reset wins and this request is `409 conflict`. **All other sessions of the user end in the same write; the session that made the request stays.**
- Every create, update, delete, reset and password change is in the [audit log](#audit-log-holds-and-search-compliance-scope) and writes one structured information log line naming the acting user and the target (`Dashboard user updated: actor …, user <id> (<name>)`), never a password or a hash.

## Operational endpoints (no `/api/v1` prefix)

`GET /healthz` (liveness, always cheap), `GET /readyz` (readiness; `503` with `Retry-After` when the storage backend is down; response `{ status, warnings }`, internals are never included), `GET /metrics` (Prometheus text, see [operations.md](operations.md#monitoring); answered only to loopback and private networks (`Api:MetricsAllowedNetworks`) and never to a request that carries `X-Forwarded-For`/`Forwarded`; `404` when switched off).

`GET /mail/config-v1.1.xml` and `GET /.well-known/autoconfig/mail/config-v1.1.xml` (with `?emailaddress=`, no sign-in) tell Thunderbird and the apps that follow it where the servers are. They answer for any address alike, so they do not tell which mailboxes or domains exist here. `POST /autodiscover/autodiscover.xml` does the same for Outlook.

`/dav/` speaks CalDAV and CardDAV (RFC 4791, 6352, 6578) for calendars and contacts; `/.well-known/caldav` and `/.well-known/carddav` lead there. Programs sign in with the address of a mailbox and an app password.

`GET /unsubscribe/{token}` shows a page with one button and `POST /unsubscribe/{token}` takes a recipient off, for links made with `one_click_unsubscribe` (see [Sending](#sending)).

## Route index

Every route the server maps, one row per method (the paths under `/api/v1` and the operational endpoints). A test compares this table with the server's routes in both directions, parameter names included: a new route must be added here and described in its section. Every `GET` route also answers `HEAD`. Paths are case-sensitive and have no trailing slash.

| Method | Path | Section |
|---|---|---|
| `GET` | `/api/v1/admin/api-keys` | [Admin keys](#admin-keys-role-admin-addition) |
| `POST` | `/api/v1/admin/api-keys` | [Admin keys](#admin-keys-role-admin-addition) |
| `DELETE` | `/api/v1/admin/api-keys/{id}` | [Admin keys](#admin-keys-role-admin-addition) |
| `GET` | `/api/v1/admin/audit` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/certificates` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/certificates` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/certificates/acme` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/certificates/acme` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/linked-servers` | [Linked servers](#linked-servers-addition) |
| `DELETE` | `/api/v1/admin/linked-servers/{serverId}` | [Linked servers](#linked-servers-addition) |
| `GET` | `/api/v1/admin/maintenance` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/maintenance/run` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/relay-routes` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `POST` | `/api/v1/admin/relay-routes` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `GET` | `/api/v1/admin/relay-routes/{id}` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `PATCH` | `/api/v1/admin/relay-routes/{id}` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `DELETE` | `/api/v1/admin/relay-routes/{id}` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `GET` | `/api/v1/admin/sending-addresses` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/sending-addresses` | [Admin](#admin-role-admin) |
| `PUT` | `/api/v1/admin/sending-addresses/{id}` | [Admin](#admin-role-admin) |
| `DELETE` | `/api/v1/admin/sending-addresses/{id}` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/settings` | [Settings](#settings) |
| `PUT` | `/api/v1/admin/settings` | [Settings](#settings) |
| `GET` | `/api/v1/admin/status` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/storage/switch` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/storage/switch/activate` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/storage/switch/confirm` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/storage/switch/finalize` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/storage/switch/preflight` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/storage/switch/rollback` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/storage/switch/start` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/tenants` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/tenants` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/tenants/by-external-id/{externalId}` | [Admin](#admin-role-admin) |
| `PUT` | `/api/v1/admin/tenants/by-external-id/{externalId}` | [Admin](#admin-role-admin) |
| `PATCH` | `/api/v1/admin/tenants/{id}` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/tenants/{id}/sending-address` | [Admin](#admin-role-admin) |
| `PUT` | `/api/v1/admin/tenants/{id}/sending-address` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/admin/tls-policies` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `POST` | `/api/v1/admin/tls-policies` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `GET` | `/api/v1/admin/tls-policies/{id}` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `PATCH` | `/api/v1/admin/tls-policies/{id}` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `DELETE` | `/api/v1/admin/tls-policies/{id}` | [Relay routes and TLS policies](#relay-routes-and-tls-policies-role-admin-addition) |
| `GET` | `/api/v1/admin/usage` | [Storage in use](#storage-in-use-addition) |
| `GET` | `/api/v1/admin/usage/daily` | [Storage in use](#storage-in-use-addition) |
| `GET` | `/api/v1/admin/users` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `POST` | `/api/v1/admin/users` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `GET` | `/api/v1/admin/users/{id}` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `PATCH` | `/api/v1/admin/users/{id}` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `DELETE` | `/api/v1/admin/users/{id}` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `POST` | `/api/v1/admin/users/{id}/access-tokens` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `DELETE` | `/api/v1/admin/users/{id}/access-tokens` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `GET` | `/api/v1/admin/users/{id}/app-passwords` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `POST` | `/api/v1/admin/users/{id}/app-passwords` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `DELETE` | `/api/v1/admin/users/{id}/app-passwords/{passwordId}` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `PUT` | `/api/v1/admin/users/{id}/external-logins/{provider}` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `DELETE` | `/api/v1/admin/users/{id}/external-logins/{provider}` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `POST` | `/api/v1/admin/users/{id}/reset-password` | [Dashboard users](#dashboard-users-role-admin-addition) |
| `GET` | `/api/v1/admin/verp-keys` | [Admin](#admin-role-admin) |
| `POST` | `/api/v1/admin/verp-keys/rotate` | [Admin](#admin-role-admin) |
| `GET` | `/api/v1/api-keys` | [Credentials](#credentials-keys-scope) |
| `POST` | `/api/v1/api-keys` | [Credentials](#credentials-keys-scope) |
| `DELETE` | `/api/v1/api-keys/{id}` | [Credentials](#credentials-keys-scope) |
| `GET` | `/api/v1/audit` | [Company](#company-addition) |
| `GET` | `/api/v1/audit/export` | [Company](#company-addition) |
| `GET` | `/api/v1/capabilities` | [Capabilities](#capabilities) |
| `GET` | `/api/v1/compliance/messages` | [Company](#company-addition) |
| `GET` | `/api/v1/compliance/messages/export` | [Company](#company-addition) |
| `GET` | `/api/v1/compliance/messages/{mailboxId}/{messageId}/raw` | [Company](#company-addition) |
| `GET` | `/api/v1/domains` | [Domains](#domains-domains-scope) |
| `POST` | `/api/v1/domains` | [Domains](#domains-domains-scope) |
| `GET` | `/api/v1/domains/{id}` | [Domains](#domains-domains-scope) |
| `DELETE` | `/api/v1/domains/{id}` | [Domains](#domains-domains-scope) |
| `POST` | `/api/v1/domains/{id}/dkim/rotate` | [Domains](#domains-domains-scope) |
| `DELETE` | `/api/v1/domains/{id}/dkim/rotate` | [Domains](#domains-domains-scope) |
| `GET` | `/api/v1/domains/{id}/dmarc-reports` | [Company](#company-addition) |
| `GET` | `/api/v1/domains/{id}/dmarc-reports/{reportId}` | [Company](#company-addition) |
| `GET` | `/api/v1/domains/{id}/inbound` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `PATCH` | `/api/v1/domains/{id}/inbound` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/domains/{id}/inbound/routes` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `POST` | `/api/v1/domains/{id}/inbound/routes` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/domains/{id}/inbound/routes/match` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/domains/{id}/inbound/routes/{routeId}` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `PATCH` | `/api/v1/domains/{id}/inbound/routes/{routeId}` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `DELETE` | `/api/v1/domains/{id}/inbound/routes/{routeId}` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/domains/{id}/records` | [Domains](#domains-domains-scope) |
| `POST` | `/api/v1/domains/{id}/verify` | [Domains](#domains-domains-scope) |
| `GET` | `/api/v1/gateway/link` | [Linked servers](#linked-servers-addition) |
| `DELETE` | `/api/v1/gateway/link` | [Linked servers](#linked-servers-addition) |
| `POST` | `/api/v1/gateway/link-requests` | [Linked servers](#linked-servers-addition) |
| `PUT` | `/api/v1/gateway/link/addresses` | [Linked servers](#linked-servers-addition) |
| `GET` | `/api/v1/gateway/mail` | [Linked servers](#linked-servers-addition) |
| `POST` | `/api/v1/gateway/mail/{messageId}/outcome` | [Linked servers](#linked-servers-addition) |
| `GET` | `/api/v1/groups` | [Company](#company-addition) |
| `POST` | `/api/v1/groups` | [Company](#company-addition) |
| `GET` | `/api/v1/groups/{id}` | [Company](#company-addition) |
| `PATCH` | `/api/v1/groups/{id}` | [Company](#company-addition) |
| `DELETE` | `/api/v1/groups/{id}` | [Company](#company-addition) |
| `GET` | `/api/v1/holds` | [Company](#company-addition) |
| `POST` | `/api/v1/holds` | [Company](#company-addition) |
| `DELETE` | `/api/v1/holds/{id}` | [Company](#company-addition) |
| `GET` | `/api/v1/identity-provider` | [Company](#company-addition) |
| `PUT` | `/api/v1/identity-provider` | [Company](#company-addition) |
| `DELETE` | `/api/v1/identity-provider` | [Company](#company-addition) |
| `GET` | `/api/v1/inbound/messages` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `DELETE` | `/api/v1/inbound/messages` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/inbound/messages/{id}` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `DELETE` | `/api/v1/inbound/messages/{id}` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/inbound/messages/{id}/attachments/{index}` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/inbound/messages/{id}/raw` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `POST` | `/api/v1/inbound/messages/{id}/retry` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/inbound/usage` | [Inbound mail](#inbound-mail-inboundread-and-inboundwrite-scopes) |
| `GET` | `/api/v1/mail-rules` | [Company](#company-addition) |
| `POST` | `/api/v1/mail-rules` | [Company](#company-addition) |
| `GET` | `/api/v1/mail-rules/{id}` | [Company](#company-addition) |
| `PUT` | `/api/v1/mail-rules/{id}` | [Company](#company-addition) |
| `DELETE` | `/api/v1/mail-rules/{id}` | [Company](#company-addition) |
| `GET` | `/api/v1/mail/address-books` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/agent-activity` | [AI access](#ai-access-addition) |
| `GET` | `/api/v1/mail/agent-consent` | [AI access](#ai-access-addition) |
| `POST` | `/api/v1/mail/agent-consent` | [AI access](#ai-access-addition) |
| `GET` | `/api/v1/mail/agents` | [AI access](#ai-access-addition) |
| `POST` | `/api/v1/mail/agents` | [AI access](#ai-access-addition) |
| `PATCH` | `/api/v1/mail/agents/{agentId}` | [AI access](#ai-access-addition) |
| `DELETE` | `/api/v1/mail/agents/{agentId}` | [AI access](#ai-access-addition) |
| `GET` | `/api/v1/mail/app-passwords` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/app-passwords` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/app-passwords/{passwordId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/calendar-events` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/calendar-events` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/calendar-events/{eventId}` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/calendar-events/{eventId}` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/calendar-events/{eventId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/calendars` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/calendars` | [Mail](#mail-addition) |
| `PATCH` | `/api/v1/mail/calendars/{calendarId}` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/calendars/{calendarId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/calendars/{calendarId}/export` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/calendars/{calendarId}/import` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/contacts` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/contacts` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/contacts/export` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/contacts/import` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/contacts/{contactId}` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/contacts/{contactId}` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/contacts/{contactId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/directory` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/events` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/free-busy` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/imports/microsoft/callback` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/link-requests/{code}` | [Linked servers](#linked-servers-addition) |
| `DELETE` | `/api/v1/mail/link-requests/{code}` | [Linked servers](#linked-servers-addition) |
| `GET` | `/api/v1/mail/linked-servers` | [Linked servers](#linked-servers-addition) |
| `POST` | `/api/v1/mail/linked-servers` | [Linked servers](#linked-servers-addition) |
| `DELETE` | `/api/v1/mail/linked-servers/{serverId}` | [Linked servers](#linked-servers-addition) |
| `GET` | `/api/v1/mail/mailboxes` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/apple-profile` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/approvals` | [AI access](#ai-access-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/approvals/{approvalId}/discard` | [AI access](#ai-access-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/approvals/{approvalId}/send` | [AI access](#ai-access-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/auto-reply` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/mailboxes/{id}/auto-reply` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/changes` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/client-settings` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/contacts` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/drafts` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/mailboxes/{id}/drafts/{messageId}` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/drafts/{messageId}/schedule` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/mailboxes/{id}/drafts/{messageId}/schedule` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/folders` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/folders` | [Mail](#mail-addition) |
| `PATCH` | `/api/v1/mail/mailboxes/{id}/folders/{folderId}` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/mailboxes/{id}/folders/{folderId}` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/folders/{folderId}/empty` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/forwarding` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/mailboxes/{id}/forwarding` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/imports` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/imports` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/imports/microsoft` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/imports/{importId}` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/imports/{importId}/cancel` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/mailboxes/{id}/imports/{importId}/content` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/imports/{importId}/finish` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/imports/{importId}/pause` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/imports/{importId}/resume` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/imports/{importId}/run-again` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/labels` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/labels` | [Mail](#mail-addition) |
| `PATCH` | `/api/v1/mail/mailboxes/{id}/labels/{labelId}` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/mailboxes/{id}/labels/{labelId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/members` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/messages` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/messages/delete` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/messages/snooze` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/messages/update` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/messages/{messageId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/messages/{messageId}/attachments/{section}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/messages/{messageId}/invitation` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/messages/{messageId}/invitation` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/messages/{messageId}/raw` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/messages/{messageId}/receipt` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/messages/{messageId}/unsubscribe` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/quarantine` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/mailboxes/{id}/quarantine/{messageId}` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/quarantine/{messageId}/release` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/rules` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/rules` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/mailboxes/{id}/rules/{ruleId}` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/mailboxes/{id}/rules/{ruleId}` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/send` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/senders` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/senders` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/mailboxes/{id}/senders/{senderId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/signature` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/mailboxes/{id}/signature` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/templates` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/templates` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/mailboxes/{id}/templates/{templateId}` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/mailboxes/{id}/templates/{templateId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/threads` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/threads/{threadId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/mailboxes/{id}/timers` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/mailboxes/{id}/uploads` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/mailboxes/{id}/uploads/{uploadId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/moderation` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/moderation/{messageId}` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/moderation/{messageId}/release` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/notifications/key` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/notifications/subscribe` | [Mail](#mail-addition) |
| `POST` | `/api/v1/mail/notifications/unsubscribe` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/preferences` | [Mail](#mail-addition) |
| `PATCH` | `/api/v1/mail/preferences` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mail/sharing/{collectionId}` | [Mail](#mail-addition) |
| `PUT` | `/api/v1/mail/sharing/{collectionId}` | [Mail](#mail-addition) |
| `DELETE` | `/api/v1/mail/sharing/{collectionId}` | [Mail](#mail-addition) |
| `GET` | `/api/v1/mailboxes` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `POST` | `/api/v1/mailboxes` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `GET` | `/api/v1/mailboxes/{id}` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `PATCH` | `/api/v1/mailboxes/{id}` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `DELETE` | `/api/v1/mailboxes/{id}` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `POST` | `/api/v1/mailboxes/{id}/aliases` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `DELETE` | `/api/v1/mailboxes/{id}/aliases/{address}` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `PUT` | `/api/v1/mailboxes/{id}/members/{userId}` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `DELETE` | `/api/v1/mailboxes/{id}/members/{userId}` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `POST` | `/api/v1/mailboxes/{id}/restore` | [Mailboxes](#mailboxes-mailboxes-scope-addition) |
| `GET` | `/api/v1/me` | [Authentication](#authentication) |
| `POST` | `/api/v1/me/password` | [Authentication](#authentication) |
| `POST` | `/api/v1/me/recovery-codes` | [Authentication](#authentication) |
| `GET` | `/api/v1/me/second-factors` | [Authentication](#authentication) |
| `POST` | `/api/v1/me/second-factors/authenticator-app` | [Authentication](#authentication) |
| `POST` | `/api/v1/me/second-factors/authenticator-app/start` | [Authentication](#authentication) |
| `POST` | `/api/v1/me/second-factors/passkey` | [Authentication](#authentication) |
| `POST` | `/api/v1/me/second-factors/passkey/start` | [Authentication](#authentication) |
| `DELETE` | `/api/v1/me/second-factors/{id}` | [Authentication](#authentication) |
| `GET` | `/api/v1/me/sessions` | [Authentication](#authentication) |
| `DELETE` | `/api/v1/me/sessions` | [Authentication](#authentication) |
| `DELETE` | `/api/v1/me/sessions/{id}` | [Authentication](#authentication) |
| `GET` | `/api/v1/messages` | [Messages](#messages-read-scope-per-message-history-historymodefull) |
| `POST` | `/api/v1/messages` | [Sending](#sending) |
| `POST` | `/api/v1/messages/raw` | [Sending](#sending) |
| `GET` | `/api/v1/messages/{id}` | [Messages](#messages-read-scope-per-message-history-historymodefull) |
| `POST` | `/api/v1/messages/{id}/cancel` | [Messages](#messages-read-scope-per-message-history-historymodefull) |
| `GET` | `/api/v1/messages/{id}/content` | [Messages](#messages-read-scope-per-message-history-historymodefull) |
| `GET` | `/api/v1/messages/{id}/events` | [Messages](#messages-read-scope-per-message-history-historymodefull) |
| `POST` | `/api/v1/messages/{id}/resend` | [Messages](#messages-read-scope-per-message-history-historymodefull) |
| `GET` | `/api/v1/people` | [Company](#company-addition) |
| `POST` | `/api/v1/people` | [Company](#company-addition) |
| `GET` | `/api/v1/people/{id}` | [Company](#company-addition) |
| `PATCH` | `/api/v1/people/{id}` | [Company](#company-addition) |
| `DELETE` | `/api/v1/people/{id}` | [Company](#company-addition) |
| `POST` | `/api/v1/people/{id}/reset-password` | [Company](#company-addition) |
| `DELETE` | `/api/v1/people/{id}/second-factors` | [Company](#company-addition) |
| `DELETE` | `/api/v1/people/{id}/sessions` | [Company](#company-addition) |
| `GET` | `/api/v1/policy` | [Company](#company-addition) |
| `PATCH` | `/api/v1/policy` | [Company](#company-addition) |
| `GET` | `/api/v1/quarantine` | [Company](#company-addition) |
| `DELETE` | `/api/v1/quarantine/{id}` | [Company](#company-addition) |
| `GET` | `/api/v1/quarantine/{id}/raw` | [Company](#company-addition) |
| `POST` | `/api/v1/quarantine/{id}/release` | [Company](#company-addition) |
| `GET` | `/api/v1/senders` | [Company](#company-addition) |
| `POST` | `/api/v1/senders` | [Company](#company-addition) |
| `DELETE` | `/api/v1/senders/{id}` | [Company](#company-addition) |
| `POST` | `/api/v1/session` | [Authentication](#authentication) |
| `DELETE` | `/api/v1/session` | [Authentication](#authentication) |
| `GET` | `/api/v1/session/company` | [Authentication](#authentication) |
| `GET` | `/api/v1/session/oidc` | [Authentication](#authentication) |
| `GET` | `/api/v1/session/oidc/callback` | [Authentication](#authentication) |
| `POST` | `/api/v1/session/passkey` | [Authentication](#authentication) |
| `POST` | `/api/v1/session/passkey/start` | [Authentication](#authentication) |
| `POST` | `/api/v1/session/second-step` | [Authentication](#authentication) |
| `GET` | `/api/v1/settings` | [Settings](#settings) |
| `PUT` | `/api/v1/settings` | [Settings](#settings) |
| `GET` | `/api/v1/smtp-credentials` | [Credentials](#credentials-keys-scope) |
| `POST` | `/api/v1/smtp-credentials` | [Credentials](#credentials-keys-scope) |
| `DELETE` | `/api/v1/smtp-credentials/{id}` | [Credentials](#credentials-keys-scope) |
| `GET` | `/api/v1/stats` | [Statistics](#statistics-read-scope) |
| `GET` | `/api/v1/stats/recent-events` | [Statistics](#statistics-read-scope) |
| `GET` | `/api/v1/suppressions` | [Suppressions](#suppressions-suppressions-scope) |
| `POST` | `/api/v1/suppressions` | [Suppressions](#suppressions-suppressions-scope) |
| `DELETE` | `/api/v1/suppressions/{address}` | [Suppressions](#suppressions-suppressions-scope) |
| `GET` | `/api/v1/usage` | [Storage in use](#storage-in-use-addition) |
| `GET` | `/api/v1/usage/daily` | [Storage in use](#storage-in-use-addition) |
| `GET` | `/api/v1/usage/mailboxes` | [Storage in use](#storage-in-use-addition) |
| `POST` | `/api/v1/webhook-events/{outboxId}/replay` | [Webhooks](#webhooks-webhooks-scope) |
| `GET` | `/api/v1/webhooks` | [Webhooks](#webhooks-webhooks-scope) |
| `POST` | `/api/v1/webhooks` | [Webhooks](#webhooks-webhooks-scope) |
| `GET` | `/api/v1/webhooks/{id}` | [Webhooks](#webhooks-webhooks-scope) |
| `PATCH` | `/api/v1/webhooks/{id}` | [Webhooks](#webhooks-webhooks-scope) |
| `DELETE` | `/api/v1/webhooks/{id}` | [Webhooks](#webhooks-webhooks-scope) |
| `GET` | `/api/v1/webhooks/{id}/attempts` | [Webhooks](#webhooks-webhooks-scope) |
| `DELETE` | `/api/v1/webhooks/{id}/previous-secret` | [Webhooks](#webhooks-webhooks-scope) |
| `POST` | `/api/v1/webhooks/{id}/rotate-secret` | [Webhooks](#webhooks-webhooks-scope) |
| `POST` | `/api/v1/webhooks/{id}/test` | [Webhooks](#webhooks-webhooks-scope) |
| `GET` | `/.well-known/oauth-authorization-server` | [AI access](#ai-access-addition) |
| `GET` | `/.well-known/oauth-protected-resource` | [AI access](#ai-access-addition) |
| `GET` | `/.well-known/oauth-protected-resource/mcp` | [AI access](#ai-access-addition) |
| `GET` | `/healthz` | [Operational endpoints](#operational-endpoints-no-apiv1-prefix) |
| `GET` | `/mcp` | [AI access](#ai-access-addition) |
| `POST` | `/mcp` | [AI access](#ai-access-addition) |
| `DELETE` | `/mcp` | [AI access](#ai-access-addition) |
| `GET` | `/metrics` | [Operational endpoints](#operational-endpoints-no-apiv1-prefix) |
| `GET` | `/oauth/authorize` | [AI access](#ai-access-addition) |
| `POST` | `/oauth/register` | [AI access](#ai-access-addition) |
| `POST` | `/oauth/revoke` | [AI access](#ai-access-addition) |
| `POST` | `/oauth/token` | [AI access](#ai-access-addition) |
| `GET` | `/readyz` | [Operational endpoints](#operational-endpoints-no-apiv1-prefix) |
| `GET` | `/scim/v2/Groups` | [Company directory](#company-directory-scim-addition) |
| `POST` | `/scim/v2/Groups` | [Company directory](#company-directory-scim-addition) |
| `GET` | `/scim/v2/Groups/{id}` | [Company directory](#company-directory-scim-addition) |
| `PUT` | `/scim/v2/Groups/{id}` | [Company directory](#company-directory-scim-addition) |
| `PATCH` | `/scim/v2/Groups/{id}` | [Company directory](#company-directory-scim-addition) |
| `DELETE` | `/scim/v2/Groups/{id}` | [Company directory](#company-directory-scim-addition) |
| `GET` | `/scim/v2/ResourceTypes` | [Company directory](#company-directory-scim-addition) |
| `GET` | `/scim/v2/Schemas` | [Company directory](#company-directory-scim-addition) |
| `GET` | `/scim/v2/ServiceProviderConfig` | [Company directory](#company-directory-scim-addition) |
| `GET` | `/scim/v2/Users` | [Company directory](#company-directory-scim-addition) |
| `POST` | `/scim/v2/Users` | [Company directory](#company-directory-scim-addition) |
| `GET` | `/scim/v2/Users/{id}` | [Company directory](#company-directory-scim-addition) |
| `PUT` | `/scim/v2/Users/{id}` | [Company directory](#company-directory-scim-addition) |
| `PATCH` | `/scim/v2/Users/{id}` | [Company directory](#company-directory-scim-addition) |
| `DELETE` | `/scim/v2/Users/{id}` | [Company directory](#company-directory-scim-addition) |
| `GET` | `/unsubscribe/{token}` | [Sending](#sending) |
| `POST` | `/unsubscribe/{token}` | [Sending](#sending) |

## Compatibility

Additive changes only within `v1`. Unknown JSON members in requests are rejected with `validation_failed`; unknown members in responses must be ignored by clients.
