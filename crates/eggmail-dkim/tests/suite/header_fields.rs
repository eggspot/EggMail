use eggmail_dkim::header_fields::HeaderFields;

fn parse(message: &str, max_fields: usize) -> HeaderFields<'_> {
    HeaderFields::parse(message.as_bytes(), max_fields).expect("few enough header fields")
}

#[test]
fn a_message_is_split_into_fields_and_a_body() {
    let headers = parse("A: 1\r\nB : two\r\n continued\r\n\tmore\r\nNoColon\r\n\r\nbody\r\n", 100);
    let raw: Vec<&[u8]> = headers.fields().iter().map(|field| field.raw()).collect();

    assert_eq!(raw, [b"A: 1\r\n".as_slice(), b"B : two\r\n continued\r\n\tmore\r\n", b"NoColon\r\n"]);
    assert!(headers.fields()[1].is_named("b"));
    assert!(!headers.fields()[1].is_named("b "));
    assert!(headers.fields()[2].name().is_empty());
    assert_eq!(headers.body(), b"body\r\n");
}

#[test]
fn a_message_without_a_blank_line_has_no_body() {
    let headers = parse("A: 1\r\nB: 2", 100);

    assert_eq!(headers.fields().len(), 2);
    assert_eq!(headers.fields()[1].raw(), b"B: 2");
    assert!(headers.body().is_empty());
}

#[test]
fn a_message_that_starts_with_a_blank_line_is_all_body() {
    let headers = parse("\r\nA: 1\r\n", 100);

    assert!(headers.fields().is_empty());
    assert_eq!(headers.body(), b"A: 1\r\n");
}

#[test]
fn the_number_of_fields_is_limited() {
    let message = "X: 1\r\n".repeat(500) + "\r\n";

    assert_eq!(parse(&message, 500).fields().len(), 500);
    assert!(HeaderFields::parse(message.as_bytes(), 499).is_err());
}

#[test]
fn signed_fields_are_selected_from_the_bottom_up_and_never_twice() {
    let headers = parse("A: 1\r\nB: 2\r\nA: 3\r\nA: 4\r\n\r\n", 100);
    let selected: Vec<&[u8]> =
        headers.select_signed(["a", "b", "a", "b", "a", "a"], Some(2)).map(|field| field.raw()).collect();

    assert_eq!(selected, [b"A: 4\r\n".as_slice(), b"B: 2\r\n", b"A: 1\r\n"]);
}
