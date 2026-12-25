use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};
use time::macros::datetime;
use url::Url;

use super::{PushKeys, new_key};

#[test]
fn a_push_service_can_check_who_sends_and_for_whom() {
    let keys = PushKeys::of_key(&new_key().unwrap(), "mail.example.com").unwrap();
    let endpoint = Url::parse("https://push.example.net/push/abc?x=1").unwrap();

    let authorization = keys.authorization_for(&endpoint, datetime!(2027-01-01 0:00 UTC)).unwrap();

    let (token, key) = authorization.strip_prefix("vapid t=").unwrap().split_once(", k=").unwrap();
    let (signed, signature) = token.rsplit_once('.').unwrap();
    let decode = |text: &str| URL_SAFE_NO_PAD.decode(text).unwrap();
    let key = decode(key);
    assert_eq!((key.len(), key.as_slice()), (65, keys.public_key()));
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, &key).verify(signed.as_bytes(), &decode(signature)).unwrap();
    let claims: Value = serde_json::from_slice(&decode(signed.split_once('.').unwrap().1)).unwrap();
    let expected =
        json!({ "aud": "https://push.example.net", "exp": 1_798_804_800, "sub": "mailto:postmaster@mail.example.com" });
    assert_eq!(claims, expected);
}
