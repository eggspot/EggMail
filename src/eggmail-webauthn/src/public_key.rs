use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_ASN1, ED25519, RSA_PKCS1_2048_8192_SHA256, RsaPublicKeyComponents, UnparsedPublicKey,
};

use crate::cbor::Cbor;

const KEY_TYPE: i64 = 1;
const ALGORITHM: i64 = 3;
const CURVE_OR_MODULUS: i64 = -1;
const X_OR_EXPONENT: i64 = -2;
const Y: i64 = -3;
const COORDINATE_BYTES: usize = 32;
const LONGEST_MODULUS: usize = 1024;

pub const ALGORITHMS: [i64; 3] = [-7, -8, -257];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PublicKey {
    P256(Vec<u8>),
    Ed25519(Vec<u8>),
    Rsa { modulus: Vec<u8>, exponent: Vec<u8> },
}

impl PublicKey {
    pub fn parse(cose: &[u8]) -> Option<Self> {
        let (key, _) = Cbor::parse(cose)?;
        let bytes = |name: i64| key.number(name).and_then(Cbor::as_bytes);
        let number = |name: i64| key.number(name).and_then(Cbor::as_int);
        match (number(KEY_TYPE)?, number(ALGORITHM)?) {
            (2, -7) if number(CURVE_OR_MODULUS) == Some(1) => {
                let (x, y) = (coordinate(bytes(X_OR_EXPONENT)?)?, coordinate(bytes(Y)?)?);
                Some(Self::P256([&[4], x, y].concat()))
            }
            (1, -8) if number(CURVE_OR_MODULUS) == Some(6) => {
                coordinate(bytes(X_OR_EXPONENT)?).map(|x| Self::Ed25519(x.to_vec()))
            }
            (3, -257) => {
                let modulus = bytes(CURVE_OR_MODULUS)?;
                let exponent = bytes(X_OR_EXPONENT)?;
                (modulus.len() <= LONGEST_MODULUS && exponent.len() <= 8)
                    .then(|| Self::Rsa { modulus: modulus.to_vec(), exponent: exponent.to_vec() })
            }
            _ => None,
        }
    }

    pub fn verifies(&self, message: &[u8], signature: &[u8]) -> bool {
        match self {
            Self::P256(point) => {
                UnparsedPublicKey::new(&ECDSA_P256_SHA256_ASN1, point).verify(message, signature).is_ok()
            }
            Self::Ed25519(point) => UnparsedPublicKey::new(&ED25519, point).verify(message, signature).is_ok(),
            Self::Rsa { modulus, exponent } => RsaPublicKeyComponents { n: modulus, e: exponent }
                .verify(&RSA_PKCS1_2048_8192_SHA256, message, signature)
                .is_ok(),
        }
    }
}

fn coordinate(bytes: &[u8]) -> Option<&[u8]> {
    (bytes.len() == COORDINATE_BYTES).then_some(bytes)
}
