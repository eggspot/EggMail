use eggmail_calendar::{CalendarError, Component, ContentLine, text};

#[test]
fn a_line_is_read_with_its_group_and_parameters() {
    let line = ContentLine::parse("item1.EMAIL;TYPE=work,pref;X-A=\"a;b:c,d\";x-b=^'q^'^nx:lan@example.com").unwrap();

    assert_eq!((line.group.as_deref(), line.name.as_str()), (Some("item1"), "EMAIL"));
    assert_eq!(line.values_of("type").collect::<Vec<_>>(), ["work", "pref"]);
    assert_eq!(line.parameter("X-A"), Some("a;b:c,d"));
    assert_eq!(line.parameter("X-B"), Some("\"q\"\nx"));
    assert_eq!(line.value, "lan@example.com");
}

#[test]
fn long_lines_are_folded_between_characters_and_read_back() {
    let summary = "Họp giao ban đầu tuần, phòng họp lớn; mang theo báo cáo ".repeat(6);
    let mut component = Component::new("VEVENT");
    component.set_text("SUMMARY", Some(&summary));

    let written = component.to_text();

    assert!(written.split("\r\n").all(|line| line.len() <= 75), "{written}");
    assert_eq!(Component::parse(&written, "VEVENT").unwrap().text_of("SUMMARY"), Some(summary));
}

#[test]
fn text_keeps_its_line_breaks_and_separators() {
    for value in ["a\nb", "a,b;c\\d", "", "\\n", "tab\there"] {
        assert_eq!(text::unescape(&text::escape(value)), value, "{value:?}");
    }

    assert_eq!(text::split("a\\;b;c\\,d;", ';'), ["a;b", "c,d", ""]);
}

#[test]
fn a_value_cannot_add_lines() {
    let line = ContentLine::new("URL", "https://example.com\r\nATTENDEE:mailto:x@example.com");
    let mut component = Component::new("VEVENT");
    component.lines.push(line);

    assert_eq!(Component::parse(&component.to_text(), "VEVENT").unwrap().lines.len(), 1);
}

#[test]
fn unbalanced_and_oversized_input_is_refused() {
    let deep = "BEGIN:A\r\n".repeat(20);
    let cases = [
        ("", CalendarError::Empty),
        ("BEGIN:VCARD\r\n", CalendarError::Unbalanced),
        ("BEGIN:VCARD\r\nEND:VEVENT\r\n", CalendarError::Unbalanced),
        ("END:VCARD\r\n", CalendarError::Unbalanced),
        ("BEGIN:VCARD\r\nno property\r\nEND:VCARD\r\n", CalendarError::MalformedLine),
        (deep.as_str(), CalendarError::TooDeep),
    ];
    for (input, error) in cases {
        assert_eq!(Component::parse_all(input), Err(error), "{input:.40}");
    }

    assert_eq!(Component::parse_all(&"A:b\n".repeat(600_000)), Err(CalendarError::TooLarge));
}
