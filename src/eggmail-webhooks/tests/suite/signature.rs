use std::collections::HashSet;

use eggmail_core::{SecretError, SecretProtector, SecretPurpose};
use eggmail_testkit::PlainSecrets;
use eggmail_webhooks::{InvalidSigningSecret, SigningSecret, UnreadableSecrets, sign, signing_secrets_of};

use crate::rig::{TENANT, endpoint_at};

const SECRET: &str = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";

fn secret(text: &str) -> SigningSecret {
    SigningSecret::parse(text).expect("a secret")
}

#[test]
fn the_reference_example_of_the_standard_gives_its_signature() {
    let payload = br#"{"test": 2432232314}"#;
    for text in [SECRET, &SECRET[6..]] {
        let signature = sign("msg_p5jXN8AQM9LWM0D4loKWxJek", 1_614_265_330, payload, &[secret(text)]);
        assert_eq!(signature, "v1,g0hM9SsE+OTPJTGt/tmIKtSyZlE3uFJELVlNIOLJ1OE=");
    }
}

#[test]
fn while_a_secret_is_rotated_each_secret_signs() {
    let (new, old) = (secret(&SigningSecret::generate_text()), secret(SECRET));
    let both = sign("evt_1", 5, b"{}", &[new.clone(), old.clone()]);
    assert_eq!(both, format!("{} {}", sign("evt_1", 5, b"{}", &[new]), sign("evt_1", 5, b"{}", &[old])));
}

#[test]
fn the_signature_covers_the_id_the_time_the_payload_and_the_secret() {
    let signatures = [
        sign("evt_1", 5, b"{}", &[secret(SECRET)]),
        sign("evt_2", 5, b"{}", &[secret(SECRET)]),
        sign("evt_1", 6, b"{}", &[secret(SECRET)]),
        sign("evt_1", 5, b"{ }", &[secret(SECRET)]),
        sign("evt_1", 5, b"{}", &[secret(&SigningSecret::generate_text())]),
    ];
    assert_eq!(HashSet::from(signatures).len(), 5);
}

#[test]
fn a_generated_secret_is_new_each_time_and_has_the_standard_form() {
    let secrets: HashSet<String> = (0..100).map(|_| SigningSecret::generate_text()).collect();
    assert_eq!(secrets.len(), 100);
    assert!(secrets.iter().all(|text| text.starts_with("whsec_") && text.len() == 38));
}

#[test]
fn text_that_is_not_base64_is_no_secret() {
    for text in ["whsec_!!!", "not base64", "whsec_YQ"] {
        assert_eq!(SigningSecret::parse(text).err(), Some(InvalidSigningSecret), "{text}");
    }
}

#[test]
fn the_secrets_of_an_endpoint_are_read_from_their_protected_text() {
    let mut endpoint = endpoint_at(TENANT, "https://hooks.example.com/");
    let mut protect = |text: &[u8], purpose| {
        endpoint.secret_protected = PlainSecrets.protect(text, purpose).expect("protected");
        signing_secrets_of(&endpoint, &PlainSecrets).map(|secrets| secrets.len())
    };
    assert_eq!(protect(format!("{SECRET} {SECRET}").as_bytes(), SecretPurpose::WebhookSecret), Ok(2));
    assert_eq!(protect(b"", SecretPurpose::WebhookSecret), Err(UnreadableSecrets::Invalid));
    assert_eq!(protect(b"\xff\xfe", SecretPurpose::WebhookSecret), Err(UnreadableSecrets::Invalid));
    assert_eq!(protect(b"whsec_!!!", SecretPurpose::WebhookSecret), Err(UnreadableSecrets::Invalid));
    let damaged = UnreadableSecrets::Protected(SecretError::Damaged);
    assert_eq!(protect(SECRET.as_bytes(), SecretPurpose::DkimKey), Err(damaged));
}
