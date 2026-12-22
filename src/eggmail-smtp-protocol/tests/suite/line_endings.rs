use eggmail_smtp_protocol::{DataProgress, DataScanner, LineEndingCheck, LineEndingViolation};
use eggmail_testkit::Random;

const PIECE_LENGTHS: [usize; 5] = [usize::MAX, 1, 2, 3, 5];

fn check_in_pieces(content: &[u8], piece_length: usize, rejects_nul: bool) -> Result<(), LineEndingViolation> {
    let mut check = LineEndingCheck::new(rejects_nul);
    content.chunks(piece_length).try_for_each(|piece| check.check(piece))?;
    check.finish()
}

#[test]
fn content_with_complete_line_endings_is_accepted_however_it_is_split() {
    for content in [
        "",
        "no line ending at all",
        "Subject: x\r\n\r\nbody\r\n",
        "\r\n\r\n\r\n",
        "a\r\nb\r\nc",
        "QUIT\r\n.\r\nMAIL FROM:<a@b.c>\r\n",
    ] {
        for piece_length in PIECE_LENGTHS {
            assert_eq!(check_in_pieces(content.as_bytes(), piece_length, true), Ok(()), "{content:?}");
        }
    }
}

#[test]
fn bare_line_endings_and_nul_are_found_however_the_content_is_split() {
    use LineEndingViolation::{BareCr, BareLf, Nul};
    let cases = [
        ("a\nb", BareLf),
        ("\n", BareLf),
        ("a\r\nb\n.\r\n", BareLf),
        ("a\rb", BareCr),
        ("a\r", BareCr),
        ("a\r\r\n", BareCr),
        ("a\r.\r\n", BareCr),
        ("a\0b", Nul),
    ];
    for (content, violation) in cases {
        for piece_length in PIECE_LENGTHS {
            assert_eq!(check_in_pieces(content.as_bytes(), piece_length, true), Err(violation), "{content:?}");
        }
    }
}

#[test]
fn a_nul_can_be_allowed() {
    assert_eq!(check_in_pieces(b"a\0b\r\n", usize::MAX, false), Ok(()));
    assert_eq!(check_in_pieces(b"a\0b\n", usize::MAX, false), Err(LineEndingViolation::BareLf));
}

#[test]
fn the_verdict_is_that_of_the_data_scanner() {
    let mut random = Random::new(9004);
    for _ in 0..5000 {
        let length = random.below(40);
        let content = random.text("ab.\r\n\0", length).into_bytes();
        let framed = [content.as_slice(), b"\r\n.\r\n"].concat();
        let mut scanned = Vec::new();
        let reference = DataScanner::new(true).scan(&framed, &mut scanned);
        let ended_early = matches!(reference, Ok(DataProgress::Complete { consumed }) if consumed != framed.len());
        if !ended_early {
            let verdict = check_in_pieces(&content, random.in_range(1..8), true);
            assert_eq!(verdict.is_ok(), reference.is_ok(), "{content:?}: {verdict:?} and {reference:?}");
        }
    }
}
