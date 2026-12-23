use super::{MboxPart, is_mbox, split, unquoted};

const FIRST: &str = "From 1650@xxx Tue Mar 05 12:34:56 +0000 2019\n";
const SECOND: &str = "From - Wed Mar  6 08:00:01 2019\n";

fn text_of<'a>(part: &MboxPart<'a>) -> Vec<&'a str> {
    part.messages.iter().map(|message| std::str::from_utf8(message).expect("text")).collect()
}

#[test]
fn messages_end_where_the_next_one_begins() {
    let file = format!("{FIRST}Subject: a\n\none\n\n{SECOND}Subject: b\n\ntwo\n\n");
    let part = split(file.as_bytes(), true, false);
    assert_eq!(text_of(&part), ["Subject: a\n\none\n", "Subject: b\n\ntwo\n"]);
    assert_eq!((part.read, part.is_inside_large_message), (file.len(), false));

    let with_crlf = file.replace('\n', "\r\n");
    let part = split(with_crlf.as_bytes(), true, false);
    assert_eq!(text_of(&part), ["Subject: a\r\n\r\none\r\n", "Subject: b\r\n\r\ntwo\r\n"]);
}

#[test]
fn an_unfinished_message_waits_for_the_next_part() {
    let first = format!("{FIRST}Subject: a\n\none\n\n");
    let file = format!("{first}{SECOND}Subject: b\n\ntw");
    let part = split(file.as_bytes(), false, false);
    assert_eq!((text_of(&part).len(), part.read), (1, first.len()));

    let cut_in_the_separator = format!("{first}From - Wed Mar");
    let part = split(cut_in_the_separator.as_bytes(), false, false);
    assert_eq!(part.messages.len(), 0);
}

#[test]
fn every_place_to_cut_a_file_gives_the_same_messages() {
    let file = format!("{FIRST}Subject: a\n\none\n\n{SECOND}Subject: b\n\ntwo\n\n{FIRST}Subject: c\n\nthree\n");
    let longest = 110;
    for size in longest..file.len() {
        let (mut offset, mut messages) = (0, Vec::new());
        while offset < file.len() {
            let end = (offset + size).min(file.len());
            let part = split(&file.as_bytes()[offset..end], end == file.len(), false);
            messages.extend(text_of(&part).into_iter().map(str::to_owned));
            assert!(part.read > 0 && !part.is_inside_large_message, "{size}");
            offset += part.read;
        }

        assert_eq!(messages, ["Subject: a\n\none\n", "Subject: b\n\ntwo\n", "Subject: c\n\nthree\n"], "{size}");
    }
}

#[test]
fn a_message_larger_than_a_part_is_left_out_and_the_next_one_found() {
    let large = format!("{FIRST}Subject: large\n\n{}\n\n", "x".repeat(500));
    let file = format!("{large}{SECOND}Subject: b\n\ntwo\n");
    for size in 100..200 {
        let (mut offset, mut messages, mut is_inside) = (0, Vec::new(), false);
        while offset < file.len() {
            let end = (offset + size).min(file.len());
            let part = split(&file.as_bytes()[offset..end], end == file.len(), is_inside);
            messages.extend(text_of(&part).into_iter().map(str::to_owned));
            offset += part.read;
            is_inside = part.is_inside_large_message;
        }

        assert_eq!(messages, ["Subject: b\n\ntwo\n"], "{size}");
    }
}

#[test]
fn a_line_of_text_that_starts_with_from_separates_nothing() {
    for line in ["From here on it rains.", "From 12 to 14:3 o'clock"] {
        let file = format!("{FIRST}Subject: a\n\none\n\n{line}\n\ntwo\n");
        assert_eq!(split(file.as_bytes(), true, false).messages.len(), 1, "{line}");
    }

    let without_blank_line = format!("{FIRST}Subject: a\n\none\n{SECOND}two\n");
    assert_eq!(split(without_blank_line.as_bytes(), true, false).messages.len(), 1);
}

#[test]
fn a_file_is_recognized_by_its_first_line() {
    assert!(is_mbox(FIRST.as_bytes()));
    for other in ["From: anna@example.com\n", "From here\n", "", "PK\u{3}\u{4}"] {
        assert!(!is_mbox(other.as_bytes()), "{other:?}");
    }
}

#[test]
fn one_quote_is_taken_off_lines_that_begin_with_from() {
    let cases = [
        ("a\n>From here\n>>From there\n", "a\nFrom here\n>From there\n"),
        (">From here\n", "From here\n"),
        ("a >From here\n> From there\n", "a >From here\n> From there\n"),
    ];
    for (quoted, expected) in cases {
        assert_eq!(*unquoted(quoted.as_bytes()), *expected.as_bytes(), "{quoted:?}");
    }
}
