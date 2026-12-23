use super::{take_flag, take_only_argument, take_value, take_values, take_word};

fn arguments(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

#[test]
fn a_value_follows_its_option_or_an_equals_sign() {
    let cases = [
        ("--user root --Hostname=a.example", Some("root"), "--Hostname=a.example"),
        ("--Hostname=a.example --user=root", Some("root"), "--Hostname=a.example"),
        ("--user=", Some(""), ""),
        ("--user=a=b", Some("a=b"), ""),
        ("--user first --user second", Some("second"), ""),
        ("--user --role admin", None, "--role admin"),
        ("--user", None, ""),
        ("--user-file x", None, "--user-file x"),
        ("", None, ""),
    ];
    for (text, value, rest) in cases {
        let mut arguments = arguments(text);
        assert_eq!(take_value(&mut arguments, "--user").as_deref(), value, "{text}");
        assert_eq!(arguments.join(" "), rest, "{text}");
    }
}

#[test]
fn an_option_can_be_repeated() {
    let mut arguments = arguments("--to a --cc b --to=c --to");
    assert_eq!(take_values(&mut arguments, "--to"), ["a", "c"]);
    assert_eq!(arguments, ["--cc", "b"]);
    assert!(take_values(&mut arguments, "--bcc").is_empty());
}

#[test]
fn a_flag_has_no_value() {
    let mut arguments = arguments("--apply x --apply --applied");
    assert!(take_flag(&mut arguments, "--apply"));
    assert_eq!(arguments, ["x", "--applied"]);
    assert!(!take_flag(&mut arguments, "--apply"));
}

#[test]
fn one_argument_is_told_from_the_options_and_their_values() {
    let cases = [
        ("example.com", Some("example.com"), ""),
        ("--Hostname a.example example.com", Some("example.com"), "--Hostname a.example"),
        ("example.com --Hostname=a.example --Acme:Enabled", Some("example.com"), "--Hostname=a.example --Acme:Enabled"),
        ("--Hostname=a.example example.com", Some("example.com"), "--Hostname=a.example"),
        ("example.com example.org --Hostname a.example", None, "--Hostname a.example"),
        ("--Hostname a.example", None, "--Hostname a.example"),
        ("", None, ""),
    ];
    for (text, argument, rest) in cases {
        let mut arguments = arguments(text);
        assert_eq!(take_only_argument(&mut arguments).as_deref(), argument, "{text}");
        assert_eq!(arguments.join(" "), rest, "{text}");
    }
}

#[test]
fn only_the_first_argument_can_be_the_word() {
    let mut arguments = arguments("records check");
    assert_eq!(take_word(&mut arguments, &["check"]), None);
    assert_eq!(take_word(&mut arguments, &["check", "records"]), Some("records"));
    assert_eq!(arguments, ["check"]);
    assert_eq!(take_word(&mut Vec::new(), &["check"]), None);
}
