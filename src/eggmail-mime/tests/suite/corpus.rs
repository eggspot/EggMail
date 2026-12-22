use std::sync::LazyLock;

use eggmail_testkit::Random;

use crate::support::{latin1, with_body};

type Entry = (&'static str, Vec<u8>);

const MEBIBYTE: usize = 1 << 20;

static CORPUS: LazyLock<Vec<Entry>> = LazyLock::new(|| {
    [
        header_blocks(),
        header_bytes(),
        encoded_words(),
        address_lists(),
        content_types(),
        part_floods(),
        multipart_structures(),
        transfer_encodings(),
        charsets(),
        attachments(),
        byte_floods(),
    ]
    .concat()
});

pub fn all() -> &'static [Entry] {
    &CORPUS
}

pub fn message(name: &str) -> &'static [u8] {
    CORPUS.iter().find(|(entry, _)| *entry == name).map(|(_, raw)| raw.as_slice()).expect("a corpus message")
}

fn text(name: &'static str, message: impl AsRef<str>) -> Entry {
    (name, latin1(message.as_ref()))
}

fn utf8(name: &'static str, message: &str) -> Entry {
    (name, message.as_bytes().to_vec())
}

fn with_headers(rest: impl AsRef<str>) -> String {
    format!("From: a@example.com\r\nTo: b@example.net\r\nSubject: nasty\r\n{}", rest.as_ref())
}

fn mixed(boundary: &str, body: impl AsRef<str>) -> String {
    let content_type = format!("multipart/mixed; boundary=\"{boundary}\"");
    with_headers(format!("MIME-Version: 1.0\r\nContent-Type: {content_type}\r\n\r\n{}", body.as_ref()))
}

fn quoted_printable(body: impl AsRef<str>) -> String {
    let fields = "Content-Type: text/plain\r\nContent-Transfer-Encoding: quoted-printable";
    with_headers(format!("{fields}\r\n\r\n{}", body.as_ref()))
}

fn in_charset(name: &'static str, charset: &str, body: &[u8]) -> Entry {
    let head = format!("From: a@example.com\r\nContent-Type: text/plain; charset={charset}\r\n\r\n");
    (name, with_body(&head, body))
}

fn numbered(count: usize, item: impl Fn(usize) -> String) -> String {
    (0..count).map(item).collect()
}

fn header_blocks() -> Vec<Entry> {
    let repeated_fields = "Subject: s\r\nDate: x\r\nContent-Type: text/plain\r\n\
                           Content-Transfer-Encoding: base64\r\nFrom: z@example.com\r\n";
    let received = "Received: from a by b; Mon, 05 Oct 2026 14:03:09 +0000\r\n";
    vec![
        text("empty", ""),
        text("only-crlf", "\r\n"),
        text("only-blank-lines", "\r\n\r\n\r\n\r\n"),
        text("headers-without-separator", "From: a@example.com\r\nSubject: cut off"),
        text("ten-thousand-headers", numbered(10_000, |i| format!("X-H{i}: v{i}\r\n")) + "\r\nbody"),
        text("hundred-thousand-tiny-headers", "a:b\r\n".repeat(100_000) + "\r\nbody"),
        text("megabyte-header-line", format!("Subject: {}\r\n\r\nbody", "a".repeat(MEBIBYTE))),
        text("five-megabytes-of-headers", format!("X-Pad: {}\r\n", "p".repeat(1000)).repeat(5000)),
        text("hundred-thousand-continuations", format!("Subject: x\r\n{}\r\nbody", " y\r\n".repeat(100_000))),
        text("blank-continuations", "Subject: x\r\n \r\n \t \r\n\t\r\nTo: a@example.com\r\n\r\nbody"),
        text("mbox-from-line", "From bob@example.com Mon Oct  5 14:03:09 2026\r\nFrom: a@example.com\r\n\r\nbody"),
        text("header-without-name", ": value\r\n:\r\n::\r\nFrom: a@example.com\r\n\r\nbody"),
        text(
            "space-in-header-name",
            "From : a@example.com\r\nSub ject: x\r\nTo\t: b@example.net\r\n\r\nbody",
        ),
        text("cut-in-header-name", "From: a@example.com\r\nSubj"),
        text("cr-line-ends", "From: a@example.com\rSubject: x\rContent-Type: text/plain\r\rbody\rbody2\r"),
        text("lf-line-ends", "From: a@example.com\nSubject: x\n\nbody\nbody2\n"),
        text("mixed-line-ends", "From: a@example.com\r\nSubject: x\nTo: b@example.net\r\n\nbody\r\nmore\n"),
        text(
            "bare-cr-header-injection",
            "Subject: hi\rBcc: evil@example.com\r\nFrom: a@example.com\r\n\r\nbody",
        ),
        text(
            "injection-by-folding",
            "Subject: hi\r\n Bcc: evil@example.com\r\nFrom: a@example.com\r\n\r\nbody",
        ),
        text(
            "repeated-singletons",
            format!("From: a@example.com\r\n{}\r\nQUJD", repeated_fields.repeat(1000)),
        ),
        text(
            "five-thousand-received",
            format!("{}From: a@example.com\r\n\r\nbody", received.repeat(5000)),
        ),
        text(
            "date-and-message-id-garbage",
            with_headers(format!("Date: {}\r\nMessage-ID: {}\r\n\r\nbody", "9".repeat(100_000), "<".repeat(50_000))),
        ),
    ]
}

fn header_bytes() -> Vec<Entry> {
    vec![
        text("nul-in-headers", "Fr\0om: a@example.com\r\nSubject: a\0b\r\n\r\nbo\0dy"),
        text("latin1-header", "From: a@example.com\r\nSubject: café über\r\n\r\nbody"),
        utf8("utf8-headers", "From: 用户 <用户@bücher.example>\r\nSubject: 世界 😀\r\n\r\nbody"),
        ("invalid-utf8-header", b"S: \xC3\x28\xA0\xA1\xE2\x82\r\n\r\nx".to_vec()),
        utf8(
            "unicode-line-separators",
            "Subject: a\u{2028}b\u{2029}c\u{85}d\r\nFrom: a@example.com\r\n\r\nbody",
        ),
    ]
}

fn encoded_words() -> Vec<Entry> {
    let odd_charsets = format!(
        "Subject: =?utf-7?Q?+2D3cAA-?= =?x-unknown?Q?=E9?= =?{}?Q?x?= =?utf-8\0?Q?x?= =?cp037?Q?=C1=C2?= \
         =?iso-2022-jp?B?GyRCJDMkcyRLJEEkTxsoQg==?= =?utf-32?B?AAAAQQ==?=\r\n\r\nbody",
        "c".repeat(5000)
    );
    vec![
        text(
            "encoded-word-injection",
            "Subject: =?utf-8?Q?hi=0D=0ABcc:_evil@example.com?=\r\n\
             From: =?utf-8?Q?x=0D=0ATo:_y?= <a@example.com>\r\n\r\nbody",
        ),
        text(
            "hundred-thousand-encoded-words",
            format!("Subject: {}\r\n\r\nbody", "=?utf-8?Q?a?=".repeat(100_000)),
        ),
        text("megabyte-encoded-word", format!("Subject: =?utf-8?B?{}?=\r\n\r\nbody", "A".repeat(MEBIBYTE))),
        text(
            "unterminated-encoded-words",
            format!("Subject: =?utf-8?B?{}\r\n\r\nbody", "=?x?".repeat(100_000)),
        ),
        text("encoded-words-in-odd-charsets", odd_charsets),
        text(
            "badly-encoded-words",
            "Subject: =?utf-8?B?!!!!?= =?utf-8?B?a?= =?utf-8?Q?=?= =?utf-8?Q?=Z?= =?utf-8?Q?==?= =?utf-8??=\
             \r\n\r\nbody",
        ),
    ]
}

fn address_lists() -> Vec<Entry> {
    let addresses: Vec<String> = (0..50_000).map(|i| format!("u{i}@example.com")).collect();
    vec![
        text("comment-bomb", format!("From: {}a@example.com\r\n\r\nbody", "(".repeat(500_000))),
        text("quote-bomb", format!("To: {}\r\n\r\nbody", "\"a".repeat(200_000))),
        text("angle-bomb", format!("To: {}\r\n\r\nbody", "<".repeat(300_000))),
        text("group-bomb", format!("To: {}\r\n\r\nbody", "a:".repeat(200_000))),
        text("fifty-thousand-addresses", format!("To: {}\r\n\r\nbody", addresses.join(", "))),
        text("only-commas", format!("To: {}\r\n\r\nbody", ",".repeat(100_000))),
        text(
            "confusing-addresses",
            "From: a@example.com>\r\n <evil@example.org\r\n\
             To: <a@example.com>, <\"x@y\"@z>, <@a:b@c>, <a@b@c>\r\n\r\nbody",
        ),
    ]
}

fn content_types() -> Vec<Entry> {
    let parameters = numbered(100_000, |i| format!("; p{i}=v"));
    let sections = numbered(500, |i| format!("; name*{i}*=%41"));
    let entry = |name, fields: &str| text(name, with_headers(format!("{fields}\r\n\r\nbody")));
    vec![
        entry("content-type-garbage", "Content-Type: ;;;;"),
        entry("hundred-thousand-parameters", &format!("Content-Type: text/plain{parameters}")),
        entry("parameter-sections-bomb", &format!("Content-Type: application/x; name*99999999=a{sections}")),
        entry(
            "absurd-parameter-charset",
            &format!("Content-Type: application/x; name*={}''abc", "x".repeat(70_000)),
        ),
        entry("unterminated-parameter", "Content-Type: text/plain; charset=\"utf-8; name=\"x"),
        entry("content-type-comment-bomb", &format!("Content-Type: text/plain {}", "(".repeat(100_000))),
        text(
            "conflicting-content-types",
            with_headers(
                "Content-Type: text/plain\r\nContent-Type: multipart/mixed; boundary=x\r\n\
                 Content-Type: application/pdf\r\n\r\n--x\r\nfoo\r\n--x--",
            ),
        ),
        text(
            "transfer-encoding-garbage",
            with_headers("Content-Type: text/plain\r\nContent-Transfer-Encoding: base64 base64\r\n\r\nQUJD"),
        ),
        entry("charset-garbage", "Content-Type: text/plain; charset=\"utf-8; rm -rf /\""),
    ]
}

fn nested_multiparts(depth: usize) -> String {
    let levels =
        numbered(depth, |i| format!("Content-Type: multipart/mixed; boundary=b{i}\r\n\r\n--b{i}\r\n"));
    format!("From: a@example.com\r\n{levels}Content-Type: text/plain\r\n\r\nx\r\n")
}

fn part_floods() -> Vec<Entry> {
    let embedded = "From: a@example.com\r\nContent-Type: message/rfc822\r\n\r\n".repeat(3000);
    let part = "--B\r\nContent-Type: text/plain\r\n\r\nx\r\n";
    let long = "b".repeat(100_000);
    let almost = "a".repeat(189);
    let unclosed = "--B\r\nContent-Type: multipart/mixed; boundary=\"C\"\r\n\r\n\
                    --C\r\nContent-Type: text/plain\r\n\r\nx\r\n";
    vec![
        text("five-thousand-nested-multiparts", nested_multiparts(5000)),
        text("three-thousand-nested-messages", format!("{embedded}Subject: innermost\r\n\r\nx\r\n")),
        text("ten-thousand-parts", mixed("B", part.repeat(10_000) + "--B--\r\n")),
        text("hundred-thousand-empty-parts", mixed("B", "--B\r\n".repeat(100_000) + "--B--\r\n")),
        text("huge-boundary", mixed(&long, format!("--{long}\r\nx\r\n--{long}--\r\n"))),
        text(
            "boundary-lookalikes",
            mixed("b", "--\r\n--b-\r\n--bb\r\n---b\r\n--b --\r\n".repeat(20_000)),
        ),
        text(
            "almost-the-boundary",
            mixed(&"a".repeat(190), format!("--{almost}b\r\n").repeat(20_000)),
        ),
        text("dash-lines", mixed("x", "\n--\n--\n--\n-".repeat(100_000))),
        text("alternating-boundaries", mixed("B", unclosed.repeat(500))),
    ]
}

fn multipart_structures() -> Vec<Entry> {
    let part = "--B\r\nContent-Type: text/plain\r\n\r\n";
    vec![
        text(
            "folded-boundary",
            with_headers("Content-Type: multipart/mixed; boundary=\"a\r\n b\"\r\n\r\n--a b\r\nx\r\n--a b--\r\n"),
        ),
        text(
            "missing-boundary",
            with_headers("Content-Type: multipart/mixed\r\n\r\n--x\r\ny\r\n--x--\r\n"),
        ),
        text("no-closing-delimiter", mixed("B", format!("{part}only part\r\n"))),
        text(
            "nested-boundary-reuse",
            mixed(
                "B",
                format!(
                    "--B\r\nContent-Type: multipart/mixed; boundary=\"B\"\r\n\r\n{part}inner\r\n--B--\r\n--B--\r\n"
                ),
            ),
        ),
        text("dash-boundary", mixed("-", "---\r\nx\r\n-----\r\n")),
        text(
            "part-after-the-closing-delimiter",
            mixed("B", format!("{part}x\r\n--B--\r\n{part}hidden\r\n--B--\r\n")),
        ),
        text(
            "boundary-inside-a-line",
            mixed("B", "preamble --B not at line start\r\n--B\r\n\r\nx\r\n--B--\r\n"),
        ),
        text(
            "megabyte-part-header",
            mixed("B", format!("--B\r\nX-Pad: {}\r\n\r\nx\r\n--B--\r\n", "p".repeat(MEBIBYTE))),
        ),
        text(
            "base64-multipart",
            with_headers(
                "Content-Type: multipart/mixed; boundary=B\r\nContent-Transfer-Encoding: base64\r\n\r\n\
                 --B\r\n\r\nx\r\n--B--\r\n",
            ),
        ),
        text(
            "base64-embedded-message",
            with_headers(
                "Content-Type: message/rfc822\r\nContent-Transfer-Encoding: base64\r\n\r\n\
                 RnJvbTogYUBleGFtcGxlLmNvbQ0KDQpoaQ==",
            ),
        ),
        text(
            "digest-without-types",
            with_headers(
                "Content-Type: multipart/digest; boundary=D\r\n\r\n\
                 --D\r\n\r\nFrom: x@example.com\r\n\r\nbody\r\n--D\r\n\r\n--D--\r\n",
            ),
        ),
        text(
            "external-body-and-partial",
            mixed(
                "B",
                "--B\r\nContent-Type: message/external-body; access-type=URL; URL=\"http://x\"\r\n\r\n\
                 Content-Type: text/plain\r\n\r\n\
                 --B\r\nContent-Type: message/partial; id=x; number=1; total=2\r\n\r\ndata\r\n--B--\r\n",
            ),
        ),
    ]
}

fn transfer_encodings() -> Vec<Entry> {
    let base64 = |content_type: &str, body: &str| {
        with_headers(format!("Content-Type: {content_type}\r\nContent-Transfer-Encoding: base64\r\n\r\n{body}"))
    };
    let lines = format!("{}\r\n", "A".repeat(76)).repeat(27_000);
    vec![
        text("truncated-base64", base64("application/pdf", "QUJDREVGRw")),
        text("base64-padding-only", base64("application/pdf", "====\r\n=\r\n")),
        text("base64-with-garbage", base64("text/plain", "QUJDéè\0!!!@@@###QUJD")),
        text(
            "two-megabytes-of-base64",
            with_headers(format!(
                "Content-Type: application/octet-stream\r\nContent-Transfer-Encoding: base64\r\n\
                 Content-Disposition: attachment; filename=big.bin\r\n\r\n{lines}"
            )),
        ),
        text(
            "odd-quoted-printable",
            quoted_printable("=\r\n=4\r\n=ZZ\r\n=3d=3D=\r\n== \r\n=\r"),
        ),
        text("megabyte-of-equals-signs", quoted_printable("=".repeat(MEBIBYTE))),
        text("megabyte-of-soft-line-breaks", quoted_printable("=\r\n".repeat(500_000))),
        text(
            "megabyte-of-trailing-spaces",
            quoted_printable(format!("x{}\r\ny", " ".repeat(MEBIBYTE))),
        ),
        text("utf7-in-base64", base64("text/plain; charset=utf-7", "KzJEM2NBQS0=\r\n")),
    ]
}

fn charsets() -> Vec<Entry> {
    let utf16: Vec<u8> = "héllo wörld".encode_utf16().flat_map(u16::to_le_bytes).collect();
    let utf32: Vec<u8> = "😀 emoji".chars().flat_map(|c| u32::from(c).to_le_bytes()).collect();
    let html = "<p>\0café \u{FFFE} 😀</p>";
    let html_head = "From: a@example.com\r\nContent-Type: text/html\r\nContent-Transfer-Encoding: 8bit\r\n\r\n";
    vec![
        in_charset("utf16-body", "utf-16", &utf16),
        in_charset("utf32-body", "utf-32", &utf32),
        in_charset("gb18030-body", "gb18030", b"\x81\x30\x81\x30\xD6\xD0\xCE\xC4\xFF\xFE"),
        in_charset("ebcdic-body", "ibm037", b"\xC1\xC2\xC3\x40\x81\x82"),
        in_charset("iso-2022-jp-body", "iso-2022-jp", b"\x1b$B$3$s$K$A$O\x1b(B hello"),
        in_charset("binary-text-body", "utf-8", b"\0\x01\x02\xFF\xFEa\0\0"),
        ("html-with-nul-and-8bit", with_body(html_head, html.as_bytes())),
    ]
}

fn attachments() -> Vec<Entry> {
    let files = numbered(1000, |i| {
        format!(
            "--B\r\nContent-Type: application/octet-stream; name=f{i}.bin\r\nContent-ID: <same@id>\r\n\
             Content-Disposition: attachment; filename=f{i}.bin\r\nContent-Transfer-Encoding: base64\r\n\r\nQUJD\r\n"
        )
    });
    let image = |fields: String| mixed("B", format!("--B\r\nContent-Type: image/png\r\n{fields}\r\n\r\nPNG\r\n--B--\r\n"));
    vec![
        text(
            "file-names-with-paths-and-controls",
            mixed(
                "B",
                "--B\r\nContent-Type: application/zip\r\n\
                 Content-Disposition: attachment; filename=\"..\\..\\..\\etc\\passwd\\0.zip\"\r\n\r\nPK\r\n\
                 --B\r\nContent-Type: application/zip; name*=utf-8''%2E%2E%2Fevil%0D%0AX%00.zip\r\n\r\nPK\r\n--B--\r\n",
            ),
        ),
        text("thousand-attachments", mixed("B", files + "--B--\r\n")),
        text("huge-content-id", image(format!("Content-ID: <{}>", "i".repeat(200_000)))),
        text(
            "two-megabyte-file-name",
            image(format!("Content-Disposition: attachment; filename=\"{}\"", "f".repeat(2 * MEBIBYTE))),
        ),
    ]
}

fn byte_floods() -> Vec<Entry> {
    let mut random = Random::new(1234);
    let spaces = format!("Subject:{}x\r\n\r\nbody", " ".repeat(MEBIBYTE));
    vec![
        ("megabyte-of-nul", vec![0; MEBIBYTE]),
        ("megabyte-of-ff", vec![0xFF; MEBIBYTE]),
        ("megabyte-of-lf", vec![b'\n'; MEBIBYTE]),
        ("megabyte-of-cr", vec![b'\r'; MEBIBYTE]),
        ("megabyte-of-colons", vec![b':'; MEBIBYTE]),
        ("megabyte-of-crlf", b"\r\n".repeat(500_000)),
        text("megabyte-of-spaces-in-subject", spaces),
        ("random-megabyte", random.bytes(MEBIBYTE)),
        ("random-structure", random.text(":-=\"<>;,()@ \r\n\tabcdefMIME", MEBIBYTE / 4).into_bytes()),
    ]
}
