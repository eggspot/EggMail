use eggmail_smtp_protocol::{DataProgress, DataScanner, DotStuffer, LineEndingViolation};
use eggmail_testkit::Random;

fn stuffed_in_pieces(message: &str, piece_length: usize) -> String {
    let mut stuffer = DotStuffer::new();
    let mut output = Vec::new();
    for piece in message.as_bytes().chunks(piece_length) {
        stuffer.write(piece, &mut output).expect("valid line endings");
    }

    stuffer.finish(&mut output).expect("a complete last line");
    String::from_utf8(output).expect("ASCII content")
}

fn stuffed(message: &str) -> String {
    stuffed_in_pieces(message, usize::MAX)
}

#[test]
fn leading_dots_are_doubled_and_the_message_is_ended() {
    let cases = [
        ("a\r\n.b\r\n", "a\r\n..b\r\n.\r\n"),
        ("..\r\n", "...\r\n.\r\n"),
        (".a\r\n", "..a\r\n.\r\n"),
        ("a.b\r\n", "a.b\r\n.\r\n"),
        ("abc", "abc\r\n.\r\n"),
        (".", "..\r\n.\r\n"),
        ("", "\r\n.\r\n"),
        ("\r\n", "\r\n.\r\n"),
    ];
    for (message, expected) in cases {
        assert_eq!(stuffed(message), expected, "{message:?}");
    }
}

#[test]
fn the_way_a_message_is_split_does_not_matter() {
    let message = "H: v\r\n\r\n.x\r\n..y\r\n\r\n.\r\nend";
    for piece_length in 1..message.len() {
        assert_eq!(stuffed_in_pieces(message, piece_length), stuffed(message));
    }
}

#[test]
fn a_message_with_bare_line_endings_is_not_sent() {
    use LineEndingViolation::{BareCr, BareLf, Nul};
    for (message, violation) in
        [("a\nb", BareLf), ("a\rb", BareCr), ("a\r\r\n", BareCr), ("a\0b", Nul), ("\n", BareLf)]
    {
        for piece_length in [usize::MAX, 1] {
            let mut stuffer = DotStuffer::new();
            let mut pieces = message.as_bytes().chunks(piece_length);
            let outcome = pieces.try_for_each(|piece| stuffer.write(piece, &mut Vec::new()));
            assert_eq!(outcome, Err(violation), "{message:?}");
        }
    }
}

#[test]
fn a_message_that_ends_in_a_carriage_return_is_not_sent() {
    let mut stuffer = DotStuffer::new();
    let mut output = Vec::new();
    stuffer.write(b"abc\r", &mut output).expect("the line feed may still come");
    assert_eq!(stuffer.finish(&mut output), Err(LineEndingViolation::BareCr));
}

#[test]
fn a_receiver_gets_back_the_same_message() {
    let mut random = Random::new(9003);
    for _ in 0..1000 {
        let message: String = (0..random.below(6))
            .map(|_| {
                let length = random.below(4);
                format!("{}{}\r\n", if random.chance(2) { "." } else { "" }, "x".repeat(length))
            })
            .collect();
        let sent = stuffed(&message);
        let mut received = Vec::new();
        let outcome = DataScanner::new(true).scan(sent.as_bytes(), &mut received);
        assert_eq!(outcome, Ok(DataProgress::Complete { consumed: sent.len() }));
        let expected = if message.is_empty() { "\r\n" } else { &message };
        assert_eq!(received, expected.as_bytes());
    }
}
