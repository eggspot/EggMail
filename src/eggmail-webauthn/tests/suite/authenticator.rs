use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, Ed25519KeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde_json::json;

pub(crate) const CHALLENGE: &[u8] = b"sixteen bytes ok";
pub(crate) const CREDENTIAL: &[u8] = b"credential-one";
pub(crate) const PRESENT_AND_VERIFIED: u8 = 0x05;
const HAS_CREDENTIAL: u8 = 0x40;

pub(crate) enum Authenticator {
    P256(EcdsaKeyPair),
    Ed25519(Ed25519KeyPair),
}

impl Authenticator {
    pub(crate) fn p256() -> Self {
        Self::P256(EcdsaKeyPair::generate(&ECDSA_P256_SHA256_ASN1_SIGNING).expect("a key"))
    }

    pub(crate) fn ed25519() -> Self {
        Self::Ed25519(Ed25519KeyPair::generate().expect("a key"))
    }

    pub(crate) fn public_key(&self) -> Vec<u8> {
        match self {
            Self::P256(pair) => {
                let point = pair.public_key().as_ref();
                let mut key = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 32];
                key.extend_from_slice(&point[1..33]);
                key.extend_from_slice(&[0x22, 0x58, 32]);
                key.extend_from_slice(&point[33..]);
                key
            }
            Self::Ed25519(pair) => {
                let mut key = vec![0xa4, 0x01, 0x01, 0x03, 0x27, 0x20, 0x06, 0x21, 0x58, 32];
                key.extend_from_slice(pair.public_key().as_ref());
                key
            }
        }
    }

    pub(crate) fn sign(&self, data: &[u8], client_data: &[u8]) -> Vec<u8> {
        let signed = [data, digest(&SHA256, client_data).as_ref()].concat();
        match self {
            Self::P256(pair) => pair.sign(&SystemRandom::new(), &signed).expect("a signature").as_ref().to_vec(),
            Self::Ed25519(pair) => pair.sign(&signed).as_ref().to_vec(),
        }
    }

    pub(crate) fn attestation(&self, site: &str, flags: u8) -> Vec<u8> {
        let mut data = authenticator_data(site, flags | HAS_CREDENTIAL, 0);
        data.extend_from_slice(&[0; 16]);
        data.extend_from_slice(&(CREDENTIAL.len() as u16).to_be_bytes());
        data.extend_from_slice(CREDENTIAL);
        data.extend_from_slice(&self.public_key());
        let mut attestation = vec![0xa3, 0x63];
        attestation.extend_from_slice(b"fmt");
        attestation.push(0x64);
        attestation.extend_from_slice(b"none");
        attestation.push(0x67);
        attestation.extend_from_slice(b"attStmt");
        attestation.push(0xa0);
        attestation.push(0x68);
        attestation.extend_from_slice(b"authData");
        attestation.push(0x59);
        attestation.extend_from_slice(&(data.len() as u16).to_be_bytes());
        attestation.extend_from_slice(&data);
        attestation
    }
}

pub(crate) fn authenticator_data(site: &str, flags: u8, sign_count: u32) -> Vec<u8> {
    let mut data = digest(&SHA256, site.as_bytes()).as_ref().to_vec();
    data.push(flags);
    data.extend_from_slice(&sign_count.to_be_bytes());
    data
}

pub(crate) fn client_data(purpose: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
    let challenge = URL_SAFE_NO_PAD.encode(challenge);
    json!({ "type": purpose, "challenge": challenge, "origin": origin, "crossOrigin": false }).to_string().into_bytes()
}
