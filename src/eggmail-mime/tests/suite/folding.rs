use eggmail_mime::folding::{fold, validate_name};
use eggmail_mime::{HeaderList, MimeError};

#[test]
fn a_short_value_stays_on_one_line() {
    assert_eq!(fold("Subject", "Hello world", false).as_deref(), Ok("Subject: Hello world\r\n"));
    assert_eq!(fold("X-Empty", "   ", false).as_deref(), Ok("X-Empty:\r\n"));
}

#[test]
fn a_long_value_is_folded_at_blanks_within_78_columns() {
    let words: Vec<String> = (0..60).map(|i| format!("word{i}")).collect();
    let value = words.join(" ");
    let folded = fold("X-Long", &value, false).expect("a foldable value");
    let lines: Vec<&str> = folded.lines().collect();
    assert!(lines.len() > 3);
    assert!(lines.iter().all(|line| line.len() <= 78), "{folded}");
    assert!(lines[1..].iter().all(|line| line.starts_with(' ')), "{folded}");
    assert_eq!(folded.replace("\r\n", ""), format!("X-Long: {value}"));
}

#[test]
fn unfolding_gives_the_value_back_with_every_blank() {
    let value = format!("a  b\tc {}  end", ["token"; 40].join(" "));
    let raw = fold("X-Test", &value, false).expect("a foldable value") + "\r\n";
    assert_eq!(HeaderList::parse(raw.as_bytes())[0].value(), value);
}

#[test]
fn a_token_longer_than_78_columns_stays_whole_on_its_own_line() {
    let token = "x".repeat(200);
    let folded = fold("X-Test", &format!("short {token} tail"), false).expect("a foldable value");
    assert!(folded.lines().any(|line| line.trim() == token), "{folded}");
}

#[test]
fn a_token_that_would_exceed_998_bytes_is_an_error() {
    for (value, allow_non_ascii) in [("x".repeat(1000), false), ("é".repeat(600), true)] {
        assert!(matches!(fold("X-Test", &value, allow_non_ascii), Err(MimeError::CannotBuild(_))));
    }
}

#[test]
fn control_characters_are_refused_in_values() {
    for value in ["a\r\nb", "a\nb", "a\rb", "a\0b", "a\u{1}b", "a\u{7f}b"] {
        assert!(matches!(fold("X-Test", value, true), Err(MimeError::HeaderInjection(_))), "{value:?}");
    }
}

#[test]
fn non_ascii_values_need_opt_in() {
    assert!(matches!(fold("X-Test", "café", false), Err(MimeError::HeaderInjection(_))));
    assert_eq!(fold("X-Test", "café", true).as_deref(), Ok("X-Test: café\r\n"));
}

#[test]
fn field_names_are_printable_ascii_without_a_colon() {
    for name in ["", "a b", "a:b", "a\r\nb", "a\0", "café"] {
        assert!(validate_name(name).is_err(), "{name:?}");
    }

    for name in ["From", "X-Custom-Header", "List-Unsubscribe-Post", "a", "X_1.2~3"] {
        assert!(validate_name(name).is_ok(), "{name}");
    }
}

#[test]
fn an_error_message_does_not_repeat_control_characters() {
    let Err(MimeError::HeaderInjection(error)) = fold("X-Te\r\nst", "v", false) else {
        panic!("the name was accepted");
    };
    assert_eq!(error.header_name, "X-Te\r\nst");
    assert!(!error.to_string().contains(['\r', '\n']));
    assert!(!error.reason.is_empty());
}
