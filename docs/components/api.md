# HTTP API (`eggmail-server`, modules `api` and `web`)

What the API promises is in [api.md](../api.md); this page says how it is built. The web server is `hyper` with a small loop of our own (decision 142), the routes are `axum`.

| Module | Contents |
|---|---|
| `web` | ports, TLS, limits, proxies, the files of the two web applications, MTA-STS policies |
| `api::authentication`, `sessions`, `external_sign_in` | who is calling: API key, admin key, access token, session; sign-in through another service |
| `api::json`, `text`, `query`, `answers`, `errors`, `downloads` | reading and writing requests: strict JSON, limits, problem details, safe downloads |
| `api::sending`, `composer`, `messages`, `send_budget` | sending, history, cancelling |
| `api::domains`, `inbound`, `suppressions`, `webhooks`, `credentials`, `statistics`, `settings` | one module per group of the reference |
| `api::mail`, `mailboxes`, `agents` | webmail and apps, mailboxes, AI access |
| `api::gateway` | linked servers |
| `api::admin`, `users`, `routing`, `usage` | what only administrators and admin keys reach |
| `domains` | DNS records of a domain, their checks, DKIM rotation, registration at the start |
| `security` | password hashes, the failed-login counter, app passwords, first administrator |
| `oidc` | sign-in with OpenID Connect |

## How a request is handled

**One caller.** Every handler receives a caller that is already authenticated and says what it may do. Asking for the tenant resolves it once (the caller's own, or the one an administrator or admin key named), and every storage call after that takes this tenant id. A resource of another tenant is a plain `404`. If a request carries an `Authorization` header, the cookie is not looked at.

**Strict input.** Bodies are read by the API itself, so the limit holds while the body arrives. Unknown members, repeated members, wrong types and bad base64 are `validation_failed` with the member's name. Attachments are decoded while they are read.

**Errors are values.** A handler returns an error with a status, a code and a sentence; anything unforeseen becomes a `500` with only the request id, and the details go to the log.

**Credentials** are looked up by their SHA-256 digest and compared in constant time. Passwords are PBKDF2-HMAC-SHA256 with 600,000 rounds, computed off the request threads; an unknown user costs the same time. The time a key was last used is written at most once a minute.

**Accounts.** Every change of a user is one write that starts from the stored row, refuses to leave the server without an enabled administrator, and ends the user's sessions in the same step (decision 84). Someone who moves to another tenant or becomes an administrator also loses mailboxes, linked servers, tokens and external sign-ins.

**Sending** goes through the same path as SMTP ([delivery.md](delivery.md#accepting-mail)). The idempotency key is stored with a digest of the request, so the same key with another body is a `409`. The memory of bodies being received is limited in all (`Api:MaxInFlightSendBytes`).

## Domains

One list says everything a domain needs in DNS, and the same list is shown, exported as a zone file, checked, and used by `mta domains records` (decision 88). Each record is `ok`, `missing`, `invalid` or `mismatch`; a lookup that failed is `pending` and changes nothing. Only the DKIM record and the return path decide whether a domain may send.

A background task checks the domains that are due, a few at a time, under a lease per domain, so replicas and "Verify now" never check or rotate one domain twice at once. When to check is in [policy.md](policy.md#domain-checks). A DKIM rotation adds a key that does not sign yet; when its record is found, it becomes the signing key and the old record stays published for 7 days.

## Settings

One catalogue lists what can be changed through the API. A value is locked when the deployment sets it. Settings of a tenant work within 30 seconds; settings of the server at the next start, and the answer says so.

## The web server

- HTTP/1.1 on the plain port, HTTP/2 with TLS, with limits on connections, header size, streams and idle time.
- The files of the web applications are read into memory at the start and found by exact path, so no request can name another file. They are served with a strict Content-Security-Policy and cached by their hashed names.
- **Behind a proxy,** name its network in `Dashboard:TrustedProxies`; then `X-Forwarded-For` and `X-Forwarded-Proto` count for the client address and the secure cookie. The list is empty by default. `/metrics` and admin keys refuse forwarded requests whatever the list says.
- `mta-sts.<domain>` hosts answer only with the policy, when `Domains:MtaStsMode` is on.
- The server listens before it takes mail, so a port that is in use stops the start before anything was accepted.

## Tests

The routes are called in process on SQLite and PostgreSQL with a controllable clock and DNS: every group with two tenants and every role, limits, strict input, and the exact answers. A test compares the routes with the reference table, another compares the shapes the dashboard and the webmail expect. Whole-server tests start the real program, and the browser tests of both web applications run against it.

## Known gaps

- There is no limit of requests per tenant; only sign-in, sending in flight, "Verify now" and AI programs are limited.
- There is no audit table. User, relay and TLS policy changes write one log line each, with who and what.
- A domain belongs to the first tenant that registers it; only the DNS records prove anything. An administrator can delete it, not move it.
- Relay route names are unique by a check before writing; two administrators at the same moment can still create the same name.
- A lease between replicas depends on their clocks: one that is more than five minutes ahead could take it early.
