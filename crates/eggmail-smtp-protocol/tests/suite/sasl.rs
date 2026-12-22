use eggmail_smtp_protocol::PlainCredentials;
use eggmail_smtp_protocol::sasl::{MAX_CREDENTIAL_BYTES, decode_base64, encode_base64};

fn credentials(authorization_id: &str, user_name: &str, password: &str) -> PlainCredentials {
    PlainCredentials {
        authorization_id: authorization_id.to_owned(),
        user_name: user_name.to_owned(),
        password: password.to_owned(),
    }
}

#[test]
fn a_plain_response_has_three_fields() {
    assert_eq!(PlainCredentials::parse(b"\0user\0pa ss"), Some(credentials("", "user", "pa ss")));
    assert_eq!(PlainCredentials::parse(b"admin\0user\0pw"), Some(credentials("admin", "user", "pw")));
    let long_password = format!("\0u\0{}", "p".repeat(MAX_CREDENTIAL_BYTES));
    let refused: [&[u8]; 9] = [
        b"",
        b"user",
        b"user\0pw",
        b"\0\0pw",
        b"\0user\0",
        b"\0user\0a\0b",
        b"\0user\0\xFF",
        b"\0\xFF\0pw",
        long_password.as_bytes(),
    ];
    for response in refused {
        assert_eq!(PlainCredentials::parse(response), None, "{response:?}");
    }
}

#[test]
fn what_a_client_sends_reads_back_the_same() {
    let credentials = credentials("", "üser", "pass wörd");
    let response = decode_base64(&credentials.initial_response()).expect("valid base64");
    assert_eq!(PlainCredentials::parse(&response), Some(credentials));
}

#[test]
fn credentials_shown_for_debugging_have_no_password() {
    let shown = format!("{:?}", credentials("", "user", "hunter2"));
    assert!(shown.contains("user") && !shown.contains("hunter2"), "{shown}");
}

#[test]
fn base64_is_read_strictly() {
    assert_eq!(decode_base64("dXNlcg=="), Some(b"user".to_vec()));
    assert_eq!(decode_base64(""), Some(vec![]));
    assert_eq!(encode_base64("Username:"), "VXNlcm5hbWU6");
    let too_long = "A".repeat(2 * MAX_CREDENTIAL_BYTES + 4);
    for text in ["dXNlcg", "dXN lcg==", "dXNlcg==\t", "!!!!", "dXNlch==", too_long.as_str()] {
        assert_eq!(decode_base64(text), None, "{text:?}");
    }
}
