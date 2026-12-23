# TLS to other servers (`eggmail-tls`)

Decides, for each recipient domain and MX host, how an outgoing connection must use TLS, checks the other side's certificate accordingly, and collects the numbers for TLS reports: MTA-STS (RFC 8461), TLS-RPT (RFC 8460), DANE for SMTP (RFC 7672, 7671, 6698) and the level an administrator set for a domain. A protocol package (decisions 4 and 135) on top of `rustls`. TLS 1.2 is the minimum everywhere.

The certificates EggMail shows itself are another subject: [acme.md](acme.md).

| Module | Contents |
|---|---|
| `policy`, `resolver` | the decision for a domain and a host |
| `peer`, `certificate`, `der` | checks a certificate chain and describes it for the record of the attempt |
| `mta_sts` | record, policy file, download, cache |
| `dane` | TLSA lookup and verification |
| `reporting` | record, collector, report, sending over HTTPS |
| `transport`, `acceptor`, `negotiated` | the TLS connection itself, client and server side |
| `signed_data` | signs the Apple mail profile ([webmail.md](webmail.md)) |

## The decision

An administrator can set a level per recipient domain ([api.md](../api.md#relay-routes-and-tls-policies-role-admin-addition)); the most specific pattern counts.

| Level | Meaning |
|---|---|
| `none` | never TLS. MTA-STS and DANE are not even asked: an explicit override |
| `may` (default) | TLS when offered, any certificate, plaintext when it fails |
| `encrypt` | TLS required, certificate not checked |
| `verify` | TLS required, trusted certificate for the MX host's name required |

In this order:

1. `none` ends it.
2. **A usable DANE record** decides alone: TLS required and checked against the record; MTA-STS is ignored for this host.
3. **A secure DANE answer without a usable record, or a failed TLSA lookup**, blocks the host. MTA-STS never overrides it.
4. **MTA-STS `enforce`**: the host must be in the policy, and TLS with a trusted certificate for its name is required.
5. **MTA-STS `testing`**: checked and reported, delivered regardless. The configured level stays the least that is required.
6. Otherwise the configured level.

When TLS is required and fails, the delivery waits and is tried again; it is never sent in plaintext and never bounced for it at once.

Certificates are checked for trust, validity in time and a matching name in the subject alternative names (no common name; `*` stands for exactly one label). Revocation is not checked, which is usual between mail servers.

## MTA-STS

- The TXT record needs exactly one valid candidate.
- The policy file: only HTTP 200, no redirects, `text/plain`, at most 64 KiB, 15 s, no proxy, and never from a private, loopback or link-local address. At most 100 `mx` lines; `max_age` at most one year.
- `*.example.com` matches exactly one more label.
- The same `id` uses the cached policy; a new `id`, or an entry older than a day, fetches again. A failed fetch keeps the cached policy and is reported. **No downgrade:** a missing or broken record leaves the cached policy in force until `max_age` ends; a policy is withdrawn with `mode: none`. A failed fetch is not repeated for 5 minutes. The cache holds 50,000 domains, in memory: a restart costs a new fetch.

## DANE

- Asked only when the MX answer was DNSSEC-authenticated, which needs `Dns:TrustAuthenticatedData` and a local validating resolver (decision 6). With the default (off), DANE never applies. `deploy/` has an Unbound for it.
- The addresses of the host are looked up first. When they are not DNSSEC-authenticated (and the host is not a signed alias), no TLSA question is asked: some name servers of unsigned zones fail on it, which would hold the mail (RFC 7672 section 2.2.2).
- A domain without MX records is its own mail host; DANE applies when the missing MX answer was authenticated.
- Records without the AD bit count as absent. Secure records of which none is usable are a failure, never a downgrade.
- Usages 2 (DANE-TA) and 3 (DANE-EE); 0 and 1 are ignored for SMTP. For usage 3 the certificate must match, without name or time check (RFC 7672 section 3.1.1). For usage 2 the chain must end at a certificate or key that matches, every link is verified, and the certificate must name the host that has the records, the MX host or the recipient domain (or the target of its alias). The host with the records is the name sent in the handshake (SNI).
- RSA (2048 bits and more) and ECDSA signatures with SHA-256, 384 and 512 are checked; at most 16 certificates and 64 signature checks per connection.
- A server that uses a hash of its trust anchor must send that certificate.

## TLS reports

- `_smtp._tls.<domain>`: `mailto:` and `https:` addresses, at most 8; other schemes are skipped, and so are HTTPS addresses with credentials, an IP address or a single label.
- Sessions are counted exactly; distinct failure lines are limited (500 per policy, 16 policies per domain and day, 100,000 domain-days), and what did not fit is counted too.
- Counting stays in memory. The server's `tls_reports` stores it every minute and at shutdown, one row per replica, domain and day, so restarts and replicas never overwrite each other. A report goes out hourly for finished days, by mail or HTTPS (gzip JSON, at most 10 MiB, no redirects, no private addresses); a failed one is tried 6 times.
- `sending-mta-ip` is `Delivery:PublicSendingIp`, or the connection's own address when that is public.

## Tests

Every rule of the decision, the parsers with random mutations, the policy download against a scripted server, certificate chains made for the test (expired, wrong name, wrong authority), DANE with matching and non-matching records of each kind, and deliveries to a scripted mail host with each policy. The fuzz targets `mta-sts`, `dane` and `tls-rpt` run nightly.

## Known gaps

- Not tried against real policies on the Internet.
- No check of revocation or OCSP stapling.
- RSA-PSS and EdDSA signatures in DANE-TA chains do not verify.
