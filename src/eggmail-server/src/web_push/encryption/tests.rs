use aws_lc_rs::agreement::{ECDH_P256, PrivateKey};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

use super::{encrypt, encrypt_with};

const CLIENT_KEY: &str = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
const AUTH_SECRET: &str = "BTBZMqHH6r4Tts7J_aSIgg";
const OWN_KEY: &str = "yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw";
const SALT: &str = "DGv6ra1nlYgDCS1FRnbzlw";
const MESSAGE: &str = "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8w\
    EqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN";

fn bytes(text: &str) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(text).unwrap()
}

#[test]
fn the_example_of_rfc_8291_comes_out_byte_for_byte() {
    let own_key = PrivateKey::from_private_key(&ECDH_P256, &bytes(OWN_KEY)).unwrap();
    let salt = bytes(SALT).try_into().unwrap();
    let content = b"When I grow up, I want to be a watermelon";

    let message = encrypt_with(content, &bytes(CLIENT_KEY), &bytes(AUTH_SECRET), &own_key, &salt).unwrap();

    assert_eq!(URL_SAFE_NO_PAD.encode(message), MESSAGE);
}

#[test]
fn every_message_uses_a_key_and_a_salt_of_its_own() {
    let encrypted = || encrypt(b"hello", &bytes(CLIENT_KEY), &bytes(AUTH_SECRET)).unwrap();

    let (one, other) = (encrypted(), encrypted());

    assert_ne!(one[..16], other[..16]);
    assert_ne!(one[21..86], other[21..86]);
}

#[test]
fn a_key_that_is_no_point_on_the_curve_is_refused() {
    assert!(encrypt(b"hello", &[4; 65], &bytes(AUTH_SECRET)).is_err());
    assert!(encrypt(b"hello", &[], &bytes(AUTH_SECRET)).is_err());
}
