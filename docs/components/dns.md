# DNS client (`eggmail-dns`)

The hand-written resolver (decisions 4 and 135): only `tokio` for sockets, `idna` for names and `aws-lc-rs` for random numbers. Every byte from the network is hostile. It does no DNSSEC validation; "authenticated" means the AD bit from a trusted local validating resolver such as Unbound (decision 6).

| Module | Contents |
|---|---|
| `resolver` | the `DnsResolver` trait everything else asks; tests give it a fixed set of answers |
| `client` | `DnsClient`: validation, cache, sharing of identical questions, CNAME following, AD handling |
| `transport` | one query in, one answer out: UDP, TCP when truncated, failover, anti-spoofing checks |
| `message`, `query`, `wire`, `records` | the packet reader and writer, without I/O |
| `names` | name normalization (IDNA), reverse and TLSA names |
| `mx` | `MxResolver`: the hosts to deliver to (RFC 5321 section 5.1) |
| `lookups` | TXT, address, PTR and TLSA conveniences |
| `system` | `/etc/resolv.conf` or the network interfaces |

## What an answer means

| Situation | Result |
|---|---|
| Records found | `NoError` with the records (CNAMEs on the way included); TTL is the smallest, clamped to the cache range |
| The name exists without this type | `NoError`, no records, negative TTL |
| NXDOMAIN | `NameError`, negative TTL. Also given, without a query, for a name that cannot exist (empty or over-long label, over 253 characters, bytes outside printable ASCII) |
| SERVFAIL, REFUSED, NOTIMP, FORMERR | that code, no records, **not cached** |
| Nothing usable (timeouts, unreachable servers, malformed or mismatching answers, a CNAME loop, a chain that is too deep) | an error with its reason |

The last two are **temporary failures** for a caller such as SPF. Only `NoError` and `NameError` are definitive. The AD bit is reported only when the server is trusted for it and set it on every answer involved.

`MxResolver` never fails with an error: it says `ok`, null MX (RFC 7505, permanent), no mail host (permanent), non-existent domain (permanent) or temporary failure. It returns at most 10 hosts with 8 addresses each, drops unspecified, loopback, multicast and broadcast addresses, and for the hosts a recipient domain names also private, link-local, CGNAT and unique-local ones and the IPv6 forms that embed them (decision 101). A host the operator chose (a relay) may be private. The result also says whether the MX answer was authenticated, for a domain without MX records too, and which domain an alias led to.

## Defaults

First wait 2 s, doubling per round up to 8 s; 3 rounds over the servers; 30 s for one question in all; TCP fallback on; EDNS0 with 1232 bytes; 10,000 cached answers kept 5 s to 1 day, negative ones at most 5 min (30 s without an SOA record); 8 CNAMEs. The deployment settings are under `Dns:` in [operations.md](../operations.md). Randomizing the case of the question (0x20) is off by default, because resolvers that normalize case would make every query time out.

`/etc/resolv.conf`: `nameserver` and `options timeout:N attempts:N` are read (clamped to 1 to 30 s and 1 to 5); `search`, `domain` and `ndots` are ignored. Without a name server there, the DNS addresses of the network interfaces are used, then `127.0.0.1`; public resolvers only when the operator allows it.

## Security

- **Spoofing.** A random 16-bit id; a new connected UDP socket per query, so the system picks a fresh source port and drops datagrams from any other address; every datagram must match id, kind and the whole question. Datagrams that do not match are ignored, not treated as the answer.
- **Hostile packets.** Every read is bounds-checked. Compression pointers must point backwards and at most 127 are followed. Names are limited to 255 bytes and 63 per label, record data must have exactly the length its type needs, and a false count in the header cannot cause a large allocation.
- **Only what was asked.** Records that do not answer the question or sit on its CNAME chain are dropped before caching; the additional section is never read.
- **Odd names** are decoded with escapes and never queried, so an MX or CNAME target with strange bytes cannot be followed.
- **TTLs** with the high bit set count as zero.

## Behaviour worth knowing

- Identical questions asked at once share one query. A caller that gives up stops only its own wait.
- A server that answers with a failure or whose socket fails is skipped for the rest of that question; one that only times out is asked again in later rounds. The server that last answered is asked first. If every server failed, the last failure code is returned.
- A FORMERR to an EDNS query is retried once without EDNS.
- Strings of a TXT record are joined; bytes map one to one to characters.

## Tests

The packet code (known packets, round trips, every truncation, random mutations, compression loops), a scripted loopback server for the transport (truncation, retry, failover, spoofed answers, case, cancellation, IPv6), cache, TTL, sharing, CNAME and AD rules with a controllable clock, and the MX cases. The fuzz target `dns-message` runs nightly.

## Known gaps

No DNSSEC validation (by design), no serving of expired answers, no prefetch, no DNS over TLS or HTTPS, no cookies (RFC 7873), no latency tracking between servers.
