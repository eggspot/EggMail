# Certificates (`eggmail-server`, module `tls`)

How EggMail gets and serves its own certificates, for SMTP, IMAP and HTTPS. TLS towards other servers is in [tls.md](tls.md). Decisions K, 19, 81, 87, 99 and 141.

| Module | Job |
|---|---|
| `acme::renewal` | decides when a certificate is due, runs one order under a lease, stores the result, records failures |
| `acme::authority`, `transport`, `issued_chain` | talks to the certificate authority (`instant-acme` over our own HTTPS client) and checks what it gets |
| `acme::challenge_listener`, `http_challenges` | the built-in server for HTTP-01 on port 80 and the tokens it answers with |
| `acme::cloudflare` | TXT records for DNS-01 |
| `acme::renewal_advice` | renewal information of the authority (ARI, RFC 9773) |
| `served_certificates`, `material`, `self_signed` | the certificates in use, their keys, the first self-signed one |
| `certificate_orders` | "request a certificate" in the dashboard |

## Which proof

`Acme:Challenge`:

| Setting | Proof | Needs |
|---|---|---|
| `Auto` without a Cloudflare token | HTTP-01 | port 80 reaching the built-in listener; no wildcard names |
| `Auto` with a token, or `Dns01` | DNS-01 | the token; no open port; wildcards work |
| `Http01` | HTTP-01 | as above; a wildcard name stops the start |

TLS-ALPN-01 is not implemented.

## One order

1. A lease of 20 minutes; another replica that holds it makes this one skip.
2. With HTTP-01, the listener must have bound its port. Otherwise **the authority is not asked** (failed checks there are rate limited): the failure says what to do and the next try is in 5 minutes.
3. The account of this directory is used, or a new one is registered and stored at once, with the external account binding when it is configured. An account the authority no longer knows is replaced; one it deactivated is not, and the failure says so.
4. The names are proved. A name that is still proved from before is skipped. With DNS-01, wildcard and base name put two values at the same record, and `Acme:PropagationDelay` passes before the authority is asked. Tokens and records are removed afterwards, also after a failure.
5. A new ES256 key is made and the certificate fetched. **It is checked before it is stored** (decision 99): it must belong to our key, cover every name, be valid now and form a chain; a chain in another order is put right.
6. Before writing, the lease is checked again: a replica that lost it drops its result.
7. The certificate's row is replaced, so every replica changes over in one step. The key is stored encrypted.

A failure of any kind is stored with its reason and tried again after 10, 20, 40 minutes and so on up to 6 hours, or when the authority asked for a longer wait (at most a day). The old certificate, or the self-signed one, stays in use.

## When to renew

When a third of the lifetime is left (`Acme:RenewAtRemainingFraction`), when the configured names changed, or when the authority says so:

- With `Acme:UseRenewalInfo` (default) the authority is asked for its suggested window. A random time in it is chosen once and kept while the window stays about the same.
- It is asked again after its `Retry-After` (between a minute and a day; 6 hours without one), and after errors from 5 minutes to 6 hours.
- The advice alone never renews a certificate younger than a day or a twentieth of its lifetime, so an authority that always says "now" cannot cause an order at every check. A certificate with a sixth of its lifetime left is renewed whatever the advice says.
- A renewal names the certificate it replaces; if the authority refuses that link, the order is made without it.

## The HTTP-01 listener

A small server of its own on `Acme:Http01BindAddress`:`Acme:Http01ListenPort`, on every replica. It answers only `GET` and `HEAD` for `/.well-known/acme-challenge/<token>`. At most 8 KiB of request head within 2 seconds, 5 seconds per request, no kept connections, 128 at once and 8 per client network. A failed bind is tried again every minute.

The authority may reach any replica, so tokens are also in the database. A replica that does not know a token reads them from there at most every 50 ms, so requests with made-up tokens cost next to nothing.

## Cloudflare

The zone is found by going up the name. A refused, slow or failing request is tried 3 times; a long `Retry-After` ends the call and lengthens the wait before the next order. A record with the same value that is already there is used and removed with the order; other records are never touched. The token appears in no message: it is replaced by `[token]` if an answer repeats it.

## Serving

- SMTP, IMAP and HTTPS ask for the certificate at every handshake and send the whole chain, so a renewed one is used by the next connection, without a restart. The store is looked at every `Tls:PollInterval`.
- A certificate that cannot be read is skipped with a log line, and the one of the same name that was loaded before stays in use.
- `/api/v1/capabilities` and `/readyz` show `acme_pending`, `acme_failing` with a category and the next try, and `self_signed_certificate`. Those answers are public, so they never carry the authority's text; administrators see it in the dashboard.
- A file given with `Tls:CertificatePath` wins over all of this.

## Tests

The rules with a controllable clock; the authority's client against a small authority of our own in the test, including every odd answer; Cloudflare against an imitation on loopback; and on CI the whole flow against [Pebble](https://github.com/letsencrypt/pebble), which really connects to our listener and really asks the DNS: issue, renew, wildcards, a failed proof, a replica answering for another, external account binding, renewal information. How to run it: [development.md](../development.md).

## Known gaps

- Not tried against Let's Encrypt itself, ZeroSSL or the real Cloudflare API.
- One DNS provider. Others can use HTTP-01.
