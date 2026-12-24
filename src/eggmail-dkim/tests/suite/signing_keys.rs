use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_dkim::{DkimError, SigningKey};

use crate::messages::key;
use crate::rfc_examples::RSA_1024_PRIVATE_KEY;

const PKCS8_HEADER_LENGTH: usize = 26;

fn pkcs1_pem(content_base64: &str) -> String {
    format!("-----BEGIN RSA PRIVATE KEY-----\n{content_base64}\n-----END RSA PRIVATE KEY-----\n")
}

#[test]
fn a_generated_key_survives_pem_and_der() {
    let key = SigningKey::generate().expect("an RSA key");
    let pem = key.to_pem().expect("a PEM file");
    let from_pem = SigningKey::from_pem(&pem).expect("a key");
    let from_der = SigningKey::from_der(&key.to_der().expect("a DER file")).expect("a key");

    assert_eq!(key.bits(), 2048);
    assert!(pem.starts_with("-----BEGIN PRIVATE KEY-----\n"));
    assert!(pem.lines().all(|line| line.len() <= 64));
    assert_eq!(from_pem.public_key(), key.public_key());
    assert_eq!(from_der.public_key(), key.public_key());
}

#[test]
fn the_older_pkcs1_format_is_accepted_too() {
    let pkcs8 = key().to_der().expect("a DER file");
    let pkcs1 = &pkcs8[PKCS8_HEADER_LENGTH..];
    let from_der = SigningKey::from_der(pkcs1).expect("a key");
    let from_pem = SigningKey::from_pem(&pkcs1_pem(&STANDARD.encode(pkcs1))).expect("a key");

    assert_eq!(from_der.public_key(), key().public_key());
    assert_eq!(from_pem.public_key(), key().public_key());
}

#[test]
fn garbage_is_not_a_key() {
    let empty = "-----BEGIN PRIVATE KEY-----\r\nAAAA\r\n-----END PRIVATE KEY-----";

    for text in ["", "not a pem", empty, "-----BEGIN PRIVATE KEY-----\r\nAAAA"] {
        assert_eq!(SigningKey::from_pem(text).map(|_| ()), Err(DkimError::UnusableKey), "{text:?}");
    }

    assert_eq!(SigningKey::from_der(&[0; 100]).map(|_| ()), Err(DkimError::UnusableKey));
}

#[test]
fn a_public_key_cannot_sign() {
    let public_key = key().public_key().expect("a public key");

    assert_eq!(SigningKey::from_der(&public_key).map(|_| ()), Err(DkimError::UnusableKey));
}

#[test]
fn a_key_below_2048_bits_is_not_used_for_signing() {
    assert_eq!(SigningKey::from_pem(&pkcs1_pem(RSA_1024_PRIVATE_KEY)).map(|_| ()), Err(DkimError::UnusableKey));
}

#[test]
fn debug_output_does_not_show_the_key() {
    assert_eq!(format!("{:?}", key()), "SigningKey(2048 bits)");
}
