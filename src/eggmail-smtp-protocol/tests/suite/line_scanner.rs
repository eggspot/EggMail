use eggmail_smtp_protocol::{LineError, next_line};

type NextLine = Result<Option<&'static [u8]>, LineError>;

#[test]
fn a_line_ends_with_cr_and_lf() {
    let cases: [(&[u8], NextLine); 9] = [
        (b"NOOP\r\nrest", Ok(Some(b"NOOP"))),
        (b"\r\n", Ok(Some(b""))),
        (b"", Ok(None)),
        (b"NOO", Ok(None)),
        (b"NOOP\r", Ok(None)),
        (b"NOOP\n", Err(LineError::BareLf)),
        (b"\n", Err(LineError::BareLf)),
        (b"NO\rOP\r\n", Err(LineError::BareCr)),
        (b"NO\rOP", Err(LineError::BareCr)),
    ];
    for (buffer, expected) in cases {
        assert_eq!(next_line(buffer, 512), expected, "{buffer:?}");
    }
}

#[test]
fn a_line_may_have_the_maximum_length_and_no_more() {
    let fits = [b"a".repeat(510).as_slice(), b"\r\n"].concat();
    let too_long = [b"a".repeat(511).as_slice(), b"\r\n"].concat();
    assert_eq!(next_line(&fits, 512), Ok(Some(&fits[..510])));
    assert_eq!(next_line(&too_long, 512), Err(LineError::TooLong));
    assert_eq!(next_line(&too_long[..511], 512), Ok(None));
    assert_eq!(next_line(&b"a".repeat(512), 512), Err(LineError::TooLong));
}
