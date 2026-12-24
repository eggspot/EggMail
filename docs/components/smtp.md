# SMTP (`eggmail-smtp-protocol`, `eggmail-smtp-server`, `eggmail-smtp-client`)

Hand-written (decisions 4 and 135). `eggmail-smtp-protocol` has no I/O: command and reply parsing, the DATA scanner that removes dot-stuffing, the client's dot stuffer, SASL PLAIN and LOGIN, xtext and the state of a session. The server and client packages add sockets, TLS, limits and time.

## Server: security properties

- Only CRLF ends a line. A bare LF or CR in a command or in message data closes the connection with `500` (SMTP smuggling). The DATA scanner never takes `\n.\r\n`, `\r.\r\n` or `\r\n.\n` for the end of a message.
- STARTTLS: any byte buffered behind the command aborts the upgrade (RFC 3207 section 4.2, CVE-2011-0411). After the handshake the session starts over.
- AUTH is offered only on encrypted sessions, or on a plain listener where the operator allowed it. A failed attempt costs a delay and counts as an error.
- Commands inside a BDAT chunk are never read as commands. BINARYMIME is not offered, so a BDAT body follows the same line-ending rule as DATA, also when a CR ends one chunk and its LF starts the next.
- Limits: line length, recipients, message size (`552`), errors per session (`421`), messages per session, time for each read and for a whole message, connections in all and per client network (an IPv6 client counts by its /64), and memory for messages being received (`452`), in all, per listener and per client network.

## Server: the service behind it

The `SmtpService` and `SessionHandler` traits are where the policy lives; `eggmail-server`'s `ingest` implements them. In order: `connect`, `authenticate`, `check_sender`, `check_recipient`, `start_message`, `receive`. A `250` is returned only once the message is stored as the configured sync mode promises ([design.md section 4.4](../design.md#44-sqlite-backend)).

- `start_message` is called at `DATA` (or the first `BDAT`), before `354`. It may refuse the message, or set a lower size limit for it, which the session enforces while it reads. A refused `BDAT` sequence is still read and discarded, as RFC 3030 requires.
- `message_refused` says that a message which was allowed to start died before `receive`: too large, no memory left, a timeout, a bad line ending, a client that went away. This lets the service count what it never saw.
- `Session::reserve_memory` takes memory for the service's own copies out of the same budget; without room the message is refused with `452` instead of growing.

A listener has one role: `Submission` (AUTH, mail of tenants), `Bounce` (signed bounce addresses only) or `Inbound` (mail for the domains tenants enabled, and bounces; [operations.md](../operations.md#inbound-mail)). Only submission offers AUTH.

## Client

One connection to one address: banner, EHLO, STARTTLS as the delivery engine decided from MTA-STS, DANE and the domain's TLS level, optional authentication (never without TLS), then transactions with PIPELINING and DATA or BDAT.

- An error says at which stage it happened and whether the end of the message had been sent; a connection that dies after that point is reported as a possible duplicate (decision R). Refusals by the server are results, not errors.
- The client never sends a bare CR or LF. Size, SMTPUTF8 and 8BITMIME are checked before the message is sent; the delivery engine has already prepared the right form ([delivery.md](delivery.md#8-bit-and-internationalized-mail)).
- A server that stops offering STARTTLS is reported (for TLS reports), and plaintext behind its `220` aborts the upgrade.
- The pool keeps idle connections (30 s, 2 per target, 256 in all), so mail to the same host skips the greeting and the handshake. A kept connection is checked with `NOOP` and handed back with `RSET`. After `Delivery:Throttle:MaxMessagesPerConnection` messages it is closed with `QUIT` (decision 117).

## Known gaps

- DSN parameters are read on RCPT but the extension is not offered.
- `REQUIRETLS`, `BINARYMIME` and `LIMITS` are not implemented.

The fuzz targets `smtp-protocol`, `smtp-session` and `smtp-client` run nightly; measurements are in [benchmarks.md](../benchmarks.md).
