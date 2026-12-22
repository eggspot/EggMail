use eggmail_smtp_protocol::xtext::{decode, encode};

#[test]
fn xtext_escapes_what_a_parameter_cannot_hold() {
    let cases =
        [("plain", "plain"), ("a+b=c", "a+2Bb+3Dc"), ("ünï", "+C3+BCn+C3+AF"), ("a b\r\n", "a+20b+0D+0A"), ("", "")];
    for (value, text) in cases {
        assert_eq!(encode(value), text);
        assert_eq!(decode(text).as_deref(), Some(value));
    }

    assert_eq!(decode("+2b").as_deref(), Some("+"));
}

#[test]
fn malformed_xtext_is_refused() {
    for text in ["+", "+2", "+GG", "a b", "a=b", "+FF", "é", "a\r"] {
        assert_eq!(decode(text), None, "{text:?}");
    }
}
