use std::slice;

use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::rsa::{KeyPair as RsaKeyPair, KeySize};
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_FIXED_SIGNING, ECDSA_P384_SHA384_FIXED_SIGNING, EcdsaKeyPair, EcdsaSigningAlgorithm,
    Ed25519KeyPair, KeyPair as _, RSA_PKCS1_SHA256, RSA_PKCS1_SHA384, RSA_PKCS1_SHA512, RSA_PSS_SHA256, RSA_PSS_SHA384,
    RSA_PSS_SHA512, RsaPublicKeyComponents, RsaSignatureEncoding,
};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::{Value, json};

use super::{Expected, TokenProblem, keys_of, person_of};

const NOW: i64 = 1_800_000_000;
const EXPECTED: Expected<'static> =
    Expected { issuer: "https://id.example.com", client_id: "mail", nonce: "of-this-attempt", now: NOW };

type Sign = dyn Fn(&[u8]) -> Vec<u8>;

struct Signer {
    published: Value,
    sign: Box<Sign>,
}

impl Signer {
    fn rsa(encoding: &'static RsaSignatureEncoding) -> Self {
        let pair = RsaKeyPair::generate(KeySize::Rsa2048).expect("a key can be made");
        let public = RsaPublicKeyComponents::<Vec<u8>>::from(pair.public_key());
        let modulus = [&[0][..], &public.n].concat();
        let published = json!({ "kty": "RSA", "n": encoded(&modulus), "e": encoded(&public.e) });
        let sign = move |message: &[u8]| {
            let mut signature = vec![0; pair.public_modulus_len()];
            pair.sign(encoding, &SystemRandom::new(), message, &mut signature).expect("the key signs");
            signature
        };
        Self { published, sign: Box::new(sign) }
    }

    fn ecdsa(algorithm: &'static EcdsaSigningAlgorithm, curve: &str) -> Self {
        let pair = EcdsaKeyPair::generate(algorithm).expect("a key can be made");
        let point = pair.public_key().as_ref()[1..].to_vec();
        let (x, y) = point.split_at(point.len() / 2);
        let published = json!({ "kty": "EC", "crv": curve, "x": encoded(x), "y": encoded(y) });
        let sign =
            move |message: &[u8]| pair.sign(&SystemRandom::new(), message).expect("the key signs").as_ref().to_vec();
        Self { published, sign: Box::new(sign) }
    }

    fn ed25519() -> Self {
        let pair = Ed25519KeyPair::generate().expect("a key can be made");
        let published = json!({ "kty": "OKP", "crv": "Ed25519", "x": encoded(pair.public_key().as_ref()) });
        Self { published, sign: Box::new(move |message: &[u8]| pair.sign(message).as_ref().to_vec()) }
    }

    fn token(&self, header: &Value) -> String {
        let claims = json!({
            "iss": EXPECTED.issuer, "sub": "anna", "aud": EXPECTED.client_id, "nonce": EXPECTED.nonce,
            "iat": NOW, "exp": NOW + 60,
        });
        let signed = format!("{}.{}", encoded(header.to_string()), encoded(claims.to_string()));
        format!("{signed}.{}", encoded((self.sign)(signed.as_bytes())))
    }

    fn published_as(&self, id: &str) -> Value {
        let mut key = self.published.clone();
        key["kid"] = json!(id);
        key
    }
}

fn encoded(bytes: impl AsRef<[u8]>) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}

fn read(token: &str, keys: &[Value]) -> Result<String, TokenProblem> {
    let keys = keys_of(json!({ "keys": keys }).to_string().as_bytes());
    person_of(token, &keys, &EXPECTED).map(|person| person.subject)
}

#[test]
fn every_supported_algorithm_is_checked_with_its_own_kind_of_key() {
    let signers = [
        ("RS256", Signer::rsa(&RSA_PKCS1_SHA256)),
        ("RS384", Signer::rsa(&RSA_PKCS1_SHA384)),
        ("RS512", Signer::rsa(&RSA_PKCS1_SHA512)),
        ("PS256", Signer::rsa(&RSA_PSS_SHA256)),
        ("PS384", Signer::rsa(&RSA_PSS_SHA384)),
        ("PS512", Signer::rsa(&RSA_PSS_SHA512)),
        ("ES256", Signer::ecdsa(&ECDSA_P256_SHA256_FIXED_SIGNING, "P-256")),
        ("ES384", Signer::ecdsa(&ECDSA_P384_SHA384_FIXED_SIGNING, "P-384")),
        ("EdDSA", Signer::ed25519()),
    ];
    for (algorithm, signer) in &signers {
        let token = signer.token(&json!({ "alg": algorithm }));
        assert_eq!(read(&token, slice::from_ref(&signer.published)), Ok("anna".to_owned()), "{algorithm}");
        for (claimed, _) in signers.iter().filter(|(other, _)| other != algorithm) {
            let token = signer.token(&json!({ "alg": claimed }));
            assert!(read(&token, slice::from_ref(&signer.published)).is_err(), "{algorithm} as {claimed}");
        }

        let stranger = Signer::ecdsa(&ECDSA_P256_SHA256_FIXED_SIGNING, "P-256");
        assert!(read(&token, &[stranger.published]).is_err(), "{algorithm} with a key of somebody else");
    }
}

#[test]
fn the_key_is_found_by_its_id_or_tried_when_the_token_names_none() {
    let [first, second] = [(); 2].map(|()| Signer::ed25519());
    let keys = [first.published_as("1"), second.published_as("2")];
    assert_eq!(read(&second.token(&json!({ "alg": "EdDSA", "kid": "2" })), &keys), Ok("anna".to_owned()));
    assert_eq!(read(&second.token(&json!({ "alg": "EdDSA" })), &keys), Ok("anna".to_owned()));
    let wrong_id = read(&second.token(&json!({ "alg": "EdDSA", "kid": "1" })), &keys);
    assert_eq!(wrong_id, Err(TokenProblem::Invalid("has a wrong signature")));
    let unknown_id = read(&second.token(&json!({ "alg": "EdDSA", "kid": "3" })), &keys);
    assert_eq!(unknown_id, Err(TokenProblem::UnknownKey));
}

#[test]
fn keys_for_other_uses_and_damaged_keys_are_skipped() {
    let signer = Signer::ed25519();
    let mut for_encryption = signer.published.clone();
    for_encryption["use"] = json!("enc");
    let mut for_another_algorithm = signer.published.clone();
    for_another_algorithm["alg"] = json!("ES256");
    let damaged = [
        json!("no key"),
        json!({ "kty": "RSA" }),
        json!({ "kty": "EC", "crv": "P-256", "x": "AA", "y": "AA" }),
        json!({ "kty": "oct", "k": "c2VjcmV0" }),
        for_encryption,
        for_another_algorithm,
    ];
    let token = signer.token(&json!({ "alg": "EdDSA" }));
    assert_eq!(read(&token, &damaged), Err(TokenProblem::UnknownKey));
    assert_eq!(read(&token, &[&damaged[..], slice::from_ref(&signer.published)].concat()), Ok("anna".to_owned()));
    assert!(keys_of(b"no JSON").is_empty());
}

#[test]
fn a_changed_or_cut_token_is_refused() {
    let signer = Signer::ed25519();
    let token = signer.token(&json!({ "alg": "EdDSA" }));
    let parts: Vec<_> = token.split('.').collect();
    let other_claims = encoded(json!({ "sub": "root" }).to_string());
    for changed in [
        String::new(),
        "...".to_owned(),
        parts[..2].join("."),
        format!("{}.{}.", parts[0], parts[1]),
        format!("{}.{other_claims}.{}", parts[0], parts[2]),
        format!("{token}A"),
        format!("{token}.{}", parts[2]),
        format!("{}.{}.{}", encoded(r#"{"alg":"none"}"#), parts[1], parts[2]),
    ] {
        assert!(read(&changed, slice::from_ref(&signer.published)).is_err(), "{changed}");
    }
}
