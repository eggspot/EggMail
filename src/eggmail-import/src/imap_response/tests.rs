use bytes::Bytes;

use super::{Response, Status, StatusKind, Value, literal_in};

fn parsed(response: &str) -> Option<Response> {
    Response::parse(&Bytes::copy_from_slice(response.as_bytes()))
}

fn data(response: &str) -> Vec<Value> {
    match parsed(response) {
        Some(Response::Data(values)) => values,
        other => panic!("no data in {response:?}: {other:?}"),
    }
}

fn word(text: &str) -> Value {
    Value::Word(text.to_owned())
}

fn text(content: &'static str) -> Value {
    Value::Text(Bytes::from_static(content.as_bytes()))
}

fn status(kind: StatusKind, code: Option<&str>, text: &str) -> Status {
    Status { kind, code: code.map(str::to_owned), text: text.to_owned() }
}

#[test]
fn status_lines_carry_their_code() {
    let cases = [
        ("a1 OK done", Response::Tagged("a1".to_owned(), status(StatusKind::Ok, None, "done"))),
        (
            "* OK [UIDVALIDITY 7] ids (are valid",
            Response::Untagged(status(StatusKind::Ok, Some("UIDVALIDITY 7"), "ids (are valid")),
        ),
        ("* bye", Response::Untagged(status(StatusKind::Bye, None, ""))),
        (
            "a2 NO [AUTHENTICATIONFAILED] wrong",
            Response::Tagged("a2".to_owned(), status(StatusKind::No, Some("AUTHENTICATIONFAILED"), "wrong")),
        ),
        ("+ ", Response::Continue),
        ("+", Response::Continue),
    ];
    for (line, expected) in cases {
        assert_eq!(parsed(line), Some(expected), "{line}");
    }

    let validity = status(StatusKind::Ok, Some("uidvalidity 7"), "");
    assert_eq!((validity.number_in("UIDVALIDITY"), validity.number_in("UIDNEXT")), (Some(7), None));
}

#[test]
fn values_nest_and_literals_stay_whole() {
    let list = data("* LIST (\\HasNoChildren \\Sent) \"/\" \"[Gmail]/A \\\"b\\\"\"");
    let expected =
        [word("LIST"), Value::List(vec![word("\\HasNoChildren"), word("\\Sent")]), text("/"), text("[Gmail]/A \"b\"")];
    assert_eq!(list, expected);

    let fetched = data("* 3 FETCH (UID 9 BODY[HEADER.FIELDS (MESSAGE-ID)] {5}\r\na)b\r\n FLAGS () X NIL)");
    let expected = Value::List(vec![
        word("UID"),
        word("9"),
        word("BODY[HEADER.FIELDS (MESSAGE-ID)]"),
        text("a)b\r\n"),
        word("FLAGS"),
        Value::List(Vec::new()),
        word("X"),
        Value::Nothing,
    ]);
    assert_eq!(fetched[2], expected);
}

#[test]
fn broken_responses_are_told_apart_from_data() {
    let nested = format!("* {}{}", "(".repeat(40), ")".repeat(40));
    for response in ["*", "a1 what", "* (a", "* a)", "* \"a", "* {9}\r\nabc", "* {x}\r\nabc", &nested] {
        assert_eq!(parsed(response), None, "{response:?}");
    }
}

#[test]
fn a_line_that_ends_with_a_size_announces_a_literal() {
    let cases =
        [("a {12}", Some((2, 12))), ("{0}", Some((0, 0))), ("a {3+}", Some((2, 3))), ("a {}", None), ("a 12}", None)];
    for (line, expected) in cases {
        assert_eq!(literal_in(line.as_bytes()), expected, "{line}");
    }
}

#[test]
fn a_response_of_countless_values_is_refused() {
    assert_eq!(parsed(&format!("* {}", "a ".repeat(2_000_001))), None);
}
