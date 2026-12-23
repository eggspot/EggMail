# SPF, DMARC, ARC and Authentication-Results (`eggmail-auth`)

A protocol package (decisions 4 and 135). It does no network I/O itself: DNS goes through `eggmail-dns`, so every rule is tested with a fixed set of answers. DNS data and message headers are hostile: every parser returns a result, bounds its work, and treats DNS timeouts and server failures as a temporary error, as the RFCs require.

| Module | Contents |
|---|---|
| `spf` | record parser, macros, `SpfEvaluator` |
| `dmarc` | record parser, `DmarcEvaluator`, the check that a foreign report address wants the reports |
| `public_suffixes` | the Public Suffix List and the organizational domain |
| `authentication_results` | writes and reads the RFC 8601 header, and decides which incoming ones to remove |
| `arc` | validates and seals ARC chains |
| `reports` | collects, writes and reads DMARC aggregate reports |

## SPF (RFC 7208)

- A whole SMTP transaction is checked: HELO and MAIL FROM (for the null sender, `postmaster@<helo>`). The result carries the status, the domain, the mechanism that matched, the explanation for a `fail`, a reason for `none` and the errors, and the lookups used.
- Exactly one `v=spf1` record; several are a `permerror`, none is `none`. The parser is strict: a syntax error anywhere is a `permerror` before anything is evaluated (section 4.6).
- All mechanisms, qualifiers, `redirect=`, `exp=` and macros; `c`, `r` and `t` only in explanations; unknown modifiers are ignored but their macros are checked.
- IPv4-mapped IPv6 clients are checked as IPv4. A malformed domain, an address literal or an all-numeric top label gives `none`.

| Limit | Value | When exceeded |
|---|---|---|
| Terms that ask DNS, across `include` and `redirect` | 10 | `permerror` |
| Terms whose lookups find nothing | 2 | `permerror` |
| MX records of one `mx` | 10 | `permerror` |
| PTR names of `ptr` and `%{p}` | 10 | the rest are ignored |
| Record length, one macro expansion | 4096 characters | `permerror` |
| Explanation | 512 characters | the default text |
| Nesting of `include` and `redirect` | 10 | `permerror` |
| Whole check | 20 s | `temperror` |

Our reading where the RFC leaves room: `exp=` and the forward lookups of `ptr` do not count; an `mx` whose hosts have no address of the client's family counts as one empty term however many hosts it names, so a client on IPv6 is not refused because a domain has several IPv4 servers; a null MX target is skipped; a DNS failure while checking `ptr` names skips that name; every other DNS failure is `temperror`.

## DMARC (RFC 7489)

- Discovery: `_dmarc.<from>`, then `_dmarc.<organizational domain>` when the first has no candidate record. Several candidates or an invalid record mean no policy, without a fallback.
- The parser tolerates whitespace, case and unknown tags; the first of a repeated tag counts; invalid optional tags fall back to their defaults. A missing or invalid `p` is accepted as `p=none` only when there is a valid `rua`.
- Alignment is strict or relaxed for SPF (only `pass`, on MAIL FROM, or HELO for a null sender) and DKIM (any passing signature).
- `sp` applies only when the record came from the organizational domain and the From domain is a subdomain. A failing message outside the `pct` sample gets the next weaker policy and is marked as such.
- Reports to another organization are sent only when `<policy-domain>._report._dmarc.<destination>` allows it; its `rua=` may narrow the address.

## Authentication-Results (RFC 8601)

Values are written as a token, an address or a quoted string. Control characters become spaces, so a hostile `header.d` can never start a new header line; non-ASCII becomes `?` unless UTF-8 is allowed. On the way in, headers that carry one of our own names, or that cannot be parsed, are removed (section 5).

## ARC (RFC 8617)

Uses the canonicalization, key records and key lookup of [dkim.md](dkim.md).

Checked, in order: every instance 1 to N has exactly one of each header, without duplicates or gaps; `cv` is `none` at 1 and `pass` afterwards, and any `cv=fail` fails the chain; the newest message signature over the message; every seal, newest first; the lowest instance whose message signature still verifies (`header.oldest-pass`). At most 50 sets, 16 KiB per header, 1024 header fields and 25 key lookups per message; keys of 1024 to 4096 bits.

Parsing is strict: duplicate or empty tags and non-ASCII are errors; `h=` in a seal, `l=` in a message signature and ARC headers in its `h=` are refused.

Sealing: the first hop writes `cv=none`, a passing chain `cv=pass`. A failed chain gets one set with `cv=fail` whose seal covers only itself; if the newest seal already says so, or 50 sets exist, or the numbers cannot be read, nothing is sealed and the reason is reported. A temporary DNS failure is marked, so a caller can defer instead of sealing a failure. Header fields are not oversigned, because later hops are expected to add some. Seal the message exactly as it leaves.

## DMARC aggregate reports

- The collector counts evaluations per policy domain and UTC day, by address, disposition, alignment, override reasons and results: at most 10,000 rows per report and 100,000 domain-days; what did not fit is counted and noted in the report's `<error>`. Messages whose policy has no `mailto:` report address are skipped.
- The writer follows the RFC's element order, replaces characters XML forbids, compresses with gzip and splits a report to fit the size limit in `rua`.
- The reader takes XML or gzip, refuses DTDs, stops at 64 MiB of decompressed text and a nesting depth of 32.

## Public Suffix List and NOTICE

`src/eggmail-auth/data/public_suffix_list.dat` is the Mozilla Public Suffix List, **embedded unmodified** (header, ICANN and private section as published). Both sections are used, so `alice.github.io` is an organization of its own.

NOTICE:

> This product embeds the Public Suffix List (https://publicsuffix.org/list/public_suffix_list.dat), which is made available under the Mozilla Public License, v. 2.0. A copy of the MPL is at https://mozilla.org/MPL/2.0/. The embedded file is unmodified and keeps its original header.
>
> List version: `2026-10-07_07-28-19_UTC`, commit `3929462652695bad04f0a27afb600974014a3c8b`, downloaded 2026-10-12.

To update it, download the file again, replace it unmodified, change the version above and run the tests of the package.

## Tests

SPF cases in the style of the openspf.org suite and the macro examples of RFC 7208; DMARC alignment tables; aggregate XML against the structure of RFC 7489 appendix C; write-and-read round trips; every tampering of an ARC chain; ARC chains sealed by MimeKit, and sets of ours that MimeKit accepted, kept as files ([testing-offline-coverage.md](../testing-offline-coverage.md)); random mutations of every parser; the fuzz targets `spf`, `auth-headers` and `dmarc-aggregate`.

## Known gaps

- ARC: `rsa-sha256` only, so a legitimate Ed25519 chain is reported as `fail`. `x=` and `t=` are not enforced. What a `cv=fail` seal covers, and the meaning of `header.oldest-pass`, are our reading of sections 5.1.1 and 5.2. Which sealers to believe is not decided here: `pass` only means that the chain is intact.
- No ZIP in the aggregate report reader; no forensic (`ruf`) reports.
- SPF results are not cached here; the resolver caches.
