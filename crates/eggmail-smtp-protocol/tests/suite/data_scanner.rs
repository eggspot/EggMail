use eggmail_smtp_protocol::{DataProgress, DataScanner, LineEndingViolation};
use eggmail_testkit::Random;

#[derive(Debug, PartialEq, Eq)]
struct Scan {
    outcome: Result<DataProgress, LineEndingViolation>,
    content: String,
    consumed: usize,
}

fn scan_in_pieces(input: &str, piece_length: usize, rejects_nul: bool) -> Scan {
    let mut scanner = DataScanner::new(rejects_nul);
    let mut output = Vec::new();
    let mut outcome = Ok(DataProgress::NeedsMore);
    let mut consumed = 0;
    for piece in input.as_bytes().chunks(piece_length) {
        outcome = scanner.scan(piece, &mut output);
        match outcome {
            Ok(DataProgress::NeedsMore) => consumed += piece.len(),
            Ok(DataProgress::Complete { consumed: in_piece }) => {
                consumed += in_piece;
                break;
            }
            Err(_) => break,
        }
    }

    assert_eq!(scanner.bytes_written(), output.len() as u64);
    Scan { outcome, content: String::from_utf8(output).expect("ASCII content"), consumed }
}

fn scan(input: &str) -> Scan {
    scan_in_pieces(input, usize::MAX, true)
}

fn content_of(input: &str) -> String {
    let scan = scan(input);
    assert!(matches!(scan.outcome, Ok(DataProgress::Complete { .. })), "{input:?}: {:?}", scan.outcome);
    scan.content
}

#[test]
fn a_message_ends_at_the_dot_line_and_loses_only_the_added_dots() {
    let cases = [
        ("Subject: hi\r\n\r\nHello\r\n.\r\n", "Subject: hi\r\n\r\nHello\r\n"),
        ("a\r\n..b\r\n...\r\n.\r\n", "a\r\n.b\r\n..\r\n"),
        (".leading\r\n.\r\n", "leading\r\n"),
        (".\r\n", ""),
    ];
    for (input, expected) in cases {
        assert_eq!(content_of(input), expected);
    }
}

#[test]
fn commands_sent_right_after_the_message_are_left_unread() {
    let input = "x\r\n.\r\nQUIT\r\n";
    assert_eq!(scan(input).consumed, input.len() - "QUIT\r\n".len());
}

#[test]
fn a_bare_line_ending_never_ends_a_message() {
    use LineEndingViolation::{BareCr, BareLf};
    let cases = [
        ("a\nb\r\n.\r\n", BareLf),
        ("a\r\nb\n.\r\n", BareLf),
        ("a\r\n.\n", BareLf),
        ("a\n.\n", BareLf),
        ("x\n.\r\nMAIL FROM:<a@b.c>\r\n", BareLf),
        ("a\rb\r\n.\r\n", BareCr),
        ("a\r\n.\rX", BareCr),
        ("a\r\r\n.\r\n", BareCr),
        ("x\r.\r\n", BareCr),
        ("x\r\n.\r\r\n", BareCr),
    ];
    for (input, violation) in cases {
        for piece_length in [usize::MAX, 1, 2, 3] {
            assert_eq!(scan_in_pieces(input, piece_length, true).outcome, Err(violation), "{input:?}");
        }
    }
}

#[test]
fn a_nul_is_refused_unless_it_is_allowed() {
    let input = "a\0b\r\n.\r\n";
    assert_eq!(scan(input).outcome, Err(LineEndingViolation::Nul));
    assert_eq!(scan_in_pieces(input, usize::MAX, false).content, "a\0b\r\n");
}

#[test]
fn the_way_a_message_is_split_does_not_matter() {
    let mut random = Random::new(9002);
    let mut inputs = vec!["H: v\r\n\r\n.dot first\r\n..two\r\nbody\r\n\r\n.\r\n".to_owned()];
    inputs.extend((0..3000).map(|_| random_message(&mut random)));
    for input in inputs {
        let whole = scan(&input);
        for piece_length in 1..8 {
            let split = scan_in_pieces(&input, piece_length, true);
            match whole.outcome {
                Ok(DataProgress::Complete { .. }) => {
                    assert_eq!((&split.content, split.consumed), (&whole.content, whole.consumed), "{input:?}");
                }
                other => assert_eq!(split.outcome, other, "{input:?} in pieces of {piece_length}"),
            }
        }
    }
}

fn random_message(random: &mut Random) -> String {
    let mut message = String::new();
    for _ in 0..random.below(8) {
        if random.chance(3) {
            message.push('.');
        }

        message.push_str(&"a".repeat(random.below(5)));
        message.push_str(match random.below(20) {
            0 => "\n",
            1 => "\r",
            _ => "\r\n",
        });
    }

    message.push_str(if random.chance(4) { "." } else { ".\r\n" });
    message
}
