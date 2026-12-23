# MIME and message format (`eggmail-mime`)

Parsing, building and header editing for RFC 5322 and MIME. A protocol package (decisions 4 and 135) without I/O: everything works on byte slices, so it can be fuzzed and measured directly.

All input is hostile. Every parser is bounded by `MimeLimits`, runs in time linear in the input (times the nesting depth when it looks for multipart boundaries) and **never fails because of a message's content**: it notes an anomaly and cuts instead. Errors are only possible when *writing*: a header that would inject a line, or a message model that cannot be built.

| Module | Contents |
|---|---|
| `header_list`, `header_names`, `field_scanner`, `parameters`, `content_type` | header fields (raw bytes, unfolded, decoded) and the structured ones, with RFC 2231 |
| `encoded_words`, `charsets`, `modified_utf7` | RFC 2047 text, character sets, IMAP mailbox names |
| `addresses` | address lists, and the one domain a From header belongs to |
| `structure`, `part`, `transfer_encoding`, `content` | the message tree, decoding, and what the history and the webmail store of a message (subject, text, HTML, attachment list) |
| `builder` | composes a message |
| `editor`, `folding`, `line_endings` | adds, removes and replaces fields without touching the rest of the bytes |
| `inspection`, `validation` | what the receive path needs to know: bare CR or LF, NUL, 8-bit bytes, line lengths, header faults |
| `downgrade` | the 7-bit form of an 8-bit message |

## 8BITMIME downgrade

For a server without 8BITMIME (RFC 6152) the message is converted: only the leaves that need it are re-encoded, every other byte is copied, and the result is signed afterwards.

* Text parts become quoted-printable or base64, others base64. A `-` that a soft line break would put at the start of a line is written `=2D`, so an encoder can never create a line that looks like a boundary.
* An embedded `message/rfc822` is a message of its own: without `MIME-Version` it gets one, and with a valid UTF-8 body and no `Content-Type` also `text/plain; charset=utf-8`.
* `multipart/*` and `message/rfc822` are never encoded as a whole (RFC 2045 section 6.4); an `8bit` label on them becomes `7bit`. `message/global*` parts are encoded as a whole, as RFC 6532 and 6533 allow.
* **Refused**, with a reason fit for a bounce: 8-bit bytes in the header fields of a nested part, in a preamble, epilogue or delimiter line; a part that declares quoted-printable, base64 or an unknown encoding and still holds 8-bit bytes; other `message/*` types; structure the parser had to keep opaque; header blocks over the limits.
* UTF-8 in the headers of the message itself (SMTPUTF8) is left alone.

## Limits

| Limit | Default | When exceeded |
|---|---|---|
| Header block | 256 KiB | scanned to find the body, not recorded |
| Header fields | 1000 | later ones not recorded |
| Line length | 998 | reported only |
| Header value read as text | 64 KiB | cut |
| Nesting depth | 20 (at most 64) | deeper parts stay opaque |
| Parts | 1000 | the rest dropped |
| Decoded bytes | 64 MiB | decoding stops |
| Parameters / addresses | 64 / 1000 | the rest dropped |
| Boundary length | 200 | treated as missing |

Stored bodies are cut at `Content:MaxStoredBodyBytes` on a character boundary and marked as cut; subjects at 2048 characters. NUL is removed from decoded text (PostgreSQL text cannot hold it), control characters in subjects and file names are replaced.

## Security properties

* A bare CR is never a line break. Bare LF and CR, NUL, a missing colon, 8-bit headers and over-long lines are reported.
* A CR, LF, NUL or other control character in a name or value to be written is refused. Text decoded from RFC 2047 may contain them; the builder will not write it back.
* A nested multipart that reuses the boundary of an outer one stays opaque.
* Decoders never expand, and their output is capped.
* UTF-7 is refused as a character set; unknown ones fall back to ASCII, UTF-8 or windows-1252.

## Behaviour notes

* Header bytes are read as UTF-8 (RFC 6532) and otherwise as windows-1252.
* Whitespace between two encoded words is dropped, and neighbouring words of one character set are decoded together, so a character split across words survives.
* The builder writes `text/plain`, `text/html`, `multipart/alternative`, `multipart/related` (inline images) and `multipart/mixed` (attachments) as needed, CRLF only, with random boundaries. An attached `message/*` part may not be encoded (RFC 2046 section 5.2.1), so it is written as it is; when it holds 8-bit bytes, control characters or over-long lines it travels in base64 as `application/octet-stream` under its own file name. Bcc is never written unless asked. Directory parts of attachment names are removed.
* Headers a caller may not set: those the builder owns and trace or authentication headers (`From`, `To`, `Subject`, `Date`, `Message-ID`, `Content-*`, `Return-Path`, `Received`, `DKIM-Signature`, `Authentication-Results`, `ARC-*`, `Resent-*`, `X-Mta-*` and others).

## Known differences from MimeKit

Trailing blanks before a hard line break in quoted-printable are dropped; an unpadded last base64 group is decoded; stray `;` and `Name addr@host` in address lists are tolerated and marked; 8-bit text without a usable character set is read as UTF-8 when valid, otherwise windows-1252; a multipart without a usable boundary is an opaque leaf.

## Known gaps

* The message must be one contiguous buffer.
* No character set from an HTML `<meta>`, no HTML cleaning (the webmail does that in the browser, [webmail.md](webmail.md)), no uuencode or yEnc, no S/MIME, PGP or TNEF.
* Encoded words are written in UTF-8 only.
* The header editor does not re-fold existing headers: original bytes stay as they are.
