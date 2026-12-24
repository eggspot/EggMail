use time::OffsetDateTime;

use super::{AuthenticatorSecret, digest_of_recovery_code, of_base32, recovery_codes, to_base32};

fn secret() -> AuthenticatorSecret {
    AuthenticatorSecret::of_bytes(b"12345678901234567890".to_vec())
}

#[test]
fn codes_are_those_of_rfc_6238() {
    for (seconds, code) in [
        (59, "287082"),
        (1_111_111_109, "081804"),
        (1_111_111_111, "050471"),
        (1_234_567_890, "005924"),
        (2_000_000_000, "279037"),
        (20_000_000_000, "353130"),
    ] {
        assert_eq!(secret().code_at(seconds / 30), code, "{seconds}");
    }
}

#[test]
fn a_code_is_good_for_its_half_minute_and_the_ones_beside_it() {
    let now = OffsetDateTime::from_unix_timestamp(1_111_111_109).expect("a time");
    let step = 1_111_111_109 / 30;
    assert_eq!(secret().step_of("081 804", now), Some(step));
    for offset in [-1, 1] {
        assert_eq!(secret().step_of(&secret().code_at(step + offset), now), Some(step + offset));
    }

    for code in [secret().code_at(step - 2), secret().code_at(step + 2), String::new(), "81804".to_owned()] {
        assert_eq!(secret().step_of(&code, now), None, "{code}");
    }
}

#[test]
fn a_secret_is_read_as_it_is_written() {
    assert_eq!(to_base32(b"foobar"), "MZXW6YTBOI");
    assert_eq!(of_base32("mzxw 6ytb-oi==").as_deref(), Some(b"foobar".as_slice()));
    assert_eq!(of_base32("mzxw1"), None);
    let generated = AuthenticatorSecret::generate();
    assert_eq!(AuthenticatorSecret::parse(&generated.to_text()).expect("readable").as_bytes(), generated.as_bytes());
    assert!(AuthenticatorSecret::parse("MZXW6YTBOI").is_none());
}

#[test]
fn an_authenticator_app_gets_the_company_and_the_name() {
    let address = secret().address("Egg Mail", "an@acme.test");
    let secret = "GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ";
    assert_eq!(address, format!("otpauth://totp/Egg%20Mail:an%40acme.test?secret={secret}&issuer=Egg%20Mail"));
}

#[test]
fn recovery_codes_differ_and_are_read_without_their_dashes() {
    let codes = recovery_codes();
    assert_eq!(codes.len(), 10);
    assert_eq!(codes.iter().collect::<std::collections::HashSet<_>>().len(), 10);
    let typed = codes[0].replace('-', " ").to_uppercase();
    assert_eq!(digest_of_recovery_code(&typed), digest_of_recovery_code(&codes[0]));
}
