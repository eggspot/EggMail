use super::{CommandScanner, Scanned, appends_message, tag_of};

const UNFINISHED: Scanned = Scanned::Unfinished;

fn literal(size: u64, is_synchronizing: bool) -> Scanned {
    Scanned::Literal { size, is_synchronizing }
}

#[test]
fn a_line_is_a_command() {
    let mut scanner = CommandScanner::default();
    assert_eq!(scanner.scan(b"a1 NO"), UNFINISHED);
    assert_eq!(scanner.scan(b"a1 NOOP\r"), UNFINISHED);
    assert_eq!(scanner.scan(b"a1 NOOP\r\na2 NOOP\r\n"), Scanned::Complete { length: 9 });
    assert_eq!(CommandScanner::default().scan(b"a1 NOOP\n"), Scanned::Complete { length: 8 });
}

#[test]
fn literals_belong_to_the_command_around_them() {
    let command = b"a1 LOGIN {4}\r\na\r\nb {3+}\r\nx{9}\r\n";
    let mut scanner = CommandScanner::default();
    assert_eq!(scanner.scan(command), literal(4, true));
    scanner.accept_literal(4);
    assert_eq!(scanner.scan(&command[..16]), UNFINISHED);
    assert_eq!(scanner.scan(command), literal(3, false));
    scanner.accept_literal(3);
    assert_eq!(scanner.scan(command), Scanned::Complete { length: command.len() });
}

#[test]
fn only_a_size_in_braces_at_the_end_announces_a_literal() {
    let cases: [(&[u8], Scanned); 8] = [
        (b"a {12}\r\n", literal(12, true)),
        (b"a {12+}\n", literal(12, false)),
        (b"a {99999999999999999999999}\r\n", literal(u64::MAX, true)),
        (b"a {12} \r\n", Scanned::Complete { length: 9 }),
        (b"a {}\r\n", Scanned::Complete { length: 6 }),
        (b"a {-1}\r\n", Scanned::Complete { length: 8 }),
        (b"a 12}\r\n", Scanned::Complete { length: 7 }),
        (b"a {1 2}\r\n", Scanned::Complete { length: 9 }),
    ];
    for (line, expected) in cases {
        assert_eq!(CommandScanner::default().scan(line), expected, "{}", String::from_utf8_lossy(line));
    }
}

#[test]
fn a_refused_command_is_answered_under_its_tag() {
    let cases = [("a1 APPEND x {5}\r\n", "a1"), ("(x) NOOP\r\n", "*"), ("\r\n", "*"), ("+ x\r\n", "*")];
    for (command, expected) in cases {
        assert_eq!(tag_of(command.as_bytes()), expected);
    }
}

#[test]
fn only_append_may_bring_a_whole_message() {
    assert!(appends_message(b"a1 append INBOX {5}\r\n"));
    for command in ["a1 LOGIN APPEND {5}\r\n", "APPEND {5}\r\n", ""] {
        assert!(!appends_message(command.as_bytes()), "{command}");
    }
}
