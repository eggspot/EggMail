use eggmail_auth::authentication_results::{AuthenticationResults, MethodResult};
use eggmail_testkit::Random;

fn field_of(result: MethodResult) -> AuthenticationResults {
    AuthenticationResults { results: vec![result], ..AuthenticationResults::new("mx.example.org") }
}

fn result(method: &str, properties: &[(&str, &str, &str)]) -> MethodResult {
    let empty = MethodResult::new(method, "pass").expect("valid keywords");
    properties.iter().fold(empty, |result, (category, name, value)| {
        result.with_property(category, name, value).expect("valid keywords")
    })
}

fn as_printable_ascii(value: &str) -> String {
    let printable = |c: char| match c {
        _ if c.is_ascii_control() => ' ',
        _ if !c.is_ascii() => '?',
        _ => c,
    };
    value.chars().map(printable).collect()
}

fn parse(body: &str) -> AuthenticationResults {
    body.parse().unwrap_or_else(|error| panic!("{body:?}: {error}"))
}

#[test]
fn written_values_are_read_back() {
    let values = [
        "example.com",
        "user@example.com",
        "with space",
        "quote\"inside",
        "back\\slash",
        "semi;colon",
        "paren(thesis)",
        "2001:db8::1",
        "a=b/c?d",
        "",
        "tab\tand\nnewline",
        "\u{e9}clair.example",
        "@example.com",
        "trailing space ",
    ];
    for value in values {
        let written = result("dkim", &[("header", "d", value), ("header", "s", "sel")]);
        let parsed = parse(&field_of(written.with_reason(value).with_comment(value)).to_field_body());
        let expected = as_printable_ascii(value);
        assert_eq!((parsed.authserv_id.as_str(), parsed.results.len()), ("mx.example.org", 1), "{value:?}");
        let read = &parsed.results[0];
        assert_eq!((read.method.as_str(), read.result.as_str()), ("dkim", "pass"), "{value:?}");
        assert_eq!(read.property("header", "d"), Some(expected.as_str()), "{value:?}");
        assert_eq!(read.property("header", "s"), Some("sel"), "{value:?}");
        assert_eq!(read.reason.as_ref(), Some(&expected), "{value:?}");
        let words: Vec<&str> = expected.split_whitespace().collect();
        assert_eq!(read.comment.clone().unwrap_or_default(), words.join(" "), "{value:?}");
    }
}

#[test]
fn random_values_are_read_back() {
    const ALPHABET: &str = "abcXYZ019 .-_@\"\\();:,=/?!#$%&'*+^`{|}~<>[]\t";
    let mut random = Random::new(20_261_012);
    for _ in 0..500 {
        let length = random.below(24);
        let value = random.text(ALPHABET, length);
        let written = result("spf", &[("smtp", "mailfrom", &value), ("policy", "x", "y")]);
        let parsed = parse(&field_of(written).to_field_body());
        let expected = as_printable_ascii(&value);
        assert_eq!(parsed.results[0].property("smtp", "mailfrom"), Some(expected.as_str()), "{value:?}");
        assert_eq!(parsed.results[0].property("policy", "x"), Some("y"), "{value:?}");
    }
}

#[test]
fn a_field_with_several_methods_is_read_back_unchanged() {
    let mut dkim = result("dkim", &[("header", "d", "example.com"), ("header", "s", "s1")]);
    dkim.method_version = Some(1);
    let written = AuthenticationResults {
        authserv_id: "mx.example.org".to_owned(),
        version: Some(1),
        results: vec![
            result("spf", &[("smtp", "mailfrom", "user@example.com")])
                .with_comment("domain of example.com designates 192.0.2.3 as permitted sender"),
            dkim,
            result("dmarc", &[("header", "from", "example.com")]).with_comment("p=REJECT sp=REJECT dis=REJECT"),
            result("arc", &[]),
        ],
    };
    assert_eq!(parse(&written.to_field_body()), written);
}
