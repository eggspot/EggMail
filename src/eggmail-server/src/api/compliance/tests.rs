use super::{Position, mbox_entry, quoted_cell};

#[test]
fn a_position_is_read_as_it_is_written() {
    for position in [
        Position::default(),
        Position { mailbox: 7, is_in_held: true, cursor: Some("MTIz.x".to_owned()) },
    ] {
        assert_eq!(Position::of_cursor(&position.to_cursor()), Some(position));
    }

    for cursor in ["", "x", "1", "1.0", "a.0.b"] {
        assert_eq!(Position::of_cursor(cursor), None, "{cursor}");
    }
}

#[test]
fn a_cell_never_becomes_a_formula() {
    assert_eq!(quoted_cell("=cmd()"), "\"'=cmd()\"");
    assert_eq!(quoted_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
}

#[test]
fn a_line_that_looks_like_the_start_of_a_message_is_quoted() {
    let entry = mbox_entry(b"Subject: x\r\n\r\nFrom here\r\n>From there\r\nend", "2026-12-24T00:00:00.000Z");
    let expected = "From eggmail 2026-12-24T00:00:00.000Z\nSubject: x\n\n>From here\n>>From there\nend\n\n";
    assert_eq!(std::str::from_utf8(&entry), Ok(expected));
}
