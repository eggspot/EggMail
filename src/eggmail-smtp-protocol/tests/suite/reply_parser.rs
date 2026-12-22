use eggmail_smtp_protocol::reply_parser::{MAX_LINE_LENGTH, MAX_LINES, MAX_UNFINISHED_LENGTH};
use eggmail_smtp_protocol::{ParsedReply, Reply, parse_reply};
use eggmail_testkit::Random;

fn complete(text: &[u8]) -> (Reply, usize) {
    match parse_reply(text) {
        ParsedReply::Complete { reply, consumed } => (reply, consumed),
        other => panic!("{:?} is {other:?}", String::from_utf8_lossy(text)),
    }
}

#[test]
fn replies_are_read_with_code_enhanced_code_and_lines() {
    let cases: [(&str, u16, Option<&str>, &[&str]); 13] = [
        ("250 2.0.0 OK queued as 12345\r\n", 250, Some("2.0.0"), &["OK queued as 12345"]),
        ("250 OK\r\n", 250, None, &["OK"]),
        (
            "250-mx.example.com Hello\r\n250-PIPELINING\r\n250 2.0.0 SIZE 100\r\n",
            250,
            Some("2.0.0"),
            &["mx.example.com Hello", "PIPELINING", "SIZE 100"],
        ),
        ("550 5.1.1 <a@b.example>: User unknown\r\n", 550, Some("5.1.1"), &["<a@b.example>: User unknown"]),
        ("550 5.7.26 DMARC\r\n", 550, Some("5.7.26"), &["DMARC"]),
        ("554 5.7.1\r\n", 554, Some("5.7.1"), &[""]),
        ("421\r\n", 421, None, &[""]),
        ("354 End data with <CR><LF>.<CR><LF>\r\n", 354, None, &["End data with <CR><LF>.<CR><LF>"]),
        ("250 9.9.9 not of this class\r\n", 250, None, &["9.9.9 not of this class"]),
        ("250 2.99999.0 five digits\r\n", 250, None, &["2.99999.0 five digits"]),
        ("250 2.0.0.1 four parts\r\n", 250, None, &["2.0.0.1 four parts"]),
        ("250 été 2.0.0 later\r\n", 250, None, &["été 2.0.0 later"]),
        ("250 ok\n", 250, None, &["ok"]),
    ];
    for (text, code, enhanced_code, lines) in cases {
        let (reply, consumed) = complete(text.as_bytes());
        assert_eq!((reply.code(), reply.enhanced_code(), consumed), (code, enhanced_code, text.len()), "{text:?}");
        assert!(reply.lines().eq(lines.iter().copied()), "{text:?}: {reply:?}");
    }
}

#[test]
fn the_enhanced_code_of_the_first_line_counts_and_is_taken_off_every_line() {
    let (reply, _) = complete(b"250-2.1.5 first\r\n250-2.9.9 second\r\n250 third\r\n");
    assert_eq!(reply.enhanced_code(), Some("2.1.5"));
    assert!(reply.lines().eq(["first", "second", "third"]));
}

#[test]
fn what_follows_a_reply_is_left_unread() {
    let text = b"250-first\r\n250 second\r\n354 go\r\n";
    assert_eq!(complete(text).1, text.len() - "354 go\r\n".len());
}

#[test]
fn an_unfinished_reply_needs_more() {
    let text = b"250-first\r\n250 2.0.0 second\r\n";
    for length in 0..text.len() {
        assert_eq!(parse_reply(&text[..length]), ParsedReply::NeedsMore, "{length} bytes");
    }
}

#[test]
fn malformed_replies_are_invalid() {
    for text in [
        "25 short\r\n",
        "2\r\n",
        "\r\n",
        "abc hello\r\n",
        "250-a\r\n251 b\r\n",
        "250xhello\r\n",
        "250 a\rb\r\n",
        "250 a\0b\r\n",
        "100 nope\r\n",
        "600 nope\r\n",
    ] {
        assert_eq!(parse_reply(text.as_bytes()), ParsedReply::Invalid, "{text:?}");
    }
}

#[test]
fn text_that_is_not_utf8_is_still_readable() {
    let (reply, _) = complete(b"550 caf\xE9\r\n");
    assert!(reply.lines().eq(["caf\u{FFFD}"]));
}

#[test]
fn a_reply_has_limits() {
    let with_lines = |count: usize| format!("{}250 end\r\n", "250-more\r\n".repeat(count - 1));
    assert_eq!(complete(with_lines(MAX_LINES).as_bytes()).0.line_count(), MAX_LINES);
    assert_eq!(parse_reply(with_lines(MAX_LINES + 1).as_bytes()), ParsedReply::Invalid);

    let unfinished = format!("250 {}", "x".repeat(MAX_LINE_LENGTH));
    assert_eq!(parse_reply(unfinished.as_bytes()), ParsedReply::Invalid);
    assert_eq!(parse_reply(format!("{unfinished}\r\n").as_bytes()), ParsedReply::Invalid);

    let long_lines = format!("250-{}\r\n", "x".repeat(4000)).repeat(MAX_UNFINISHED_LENGTH / 4000 + 1);
    assert_eq!(parse_reply(long_lines.as_bytes()), ParsedReply::Invalid);
}

#[test]
fn random_replies_read_back_the_same() {
    const PIECES: &[&str] = &[
        "250", "550", "451", "354", "200", "199", "600", "25", "-", " ", "2.0.0", "5.1.1", "4.7.0", "2.1", "9.9.9",
        "2.",
        "OK", "queued", "\u{e9}", "\r\n", "\n", "\r", "\0", "x",
    ];
    let mut random = Random::new(9005);
    let mut complete_count = 0;
    for _ in 0..40_000 {
        let mut text: String = (0..random.in_range(1..14)).map(|_| *random.pick(PIECES)).collect();
        if random.chance(2) {
            text.push_str("\r\n");
        }

        if let ParsedReply::Complete { reply, consumed } = parse_reply(text.as_bytes()) {
            complete_count += 1;
            assert!(consumed <= text.len());
            let mut written = Vec::new();
            reply.append_to(&mut written, true);
            let (again, _) = complete(&written);
            assert_eq!((again.code(), again.enhanced_code()), (reply.code(), reply.enhanced_code()), "{text:?}");
            assert!(again.lines().eq(reply.lines()) || reply.lines().any(|line| line.contains('.')), "{text:?}");
        }
    }

    assert!(complete_count > 500, "only {complete_count} replies were complete");
}
