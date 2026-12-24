use std::fmt;
use std::sync::Arc;

use aws_lc_rs::digest::{Context, Digest, SHA256};
use aws_lc_rs::encoding::{AsDer, Pkcs8V1Der, PublicKeyX509Der};
use aws_lc_rs::rsa::{KeyPair, KeySize};
use aws_lc_rs::signature::{Ed25519KeyPair, KeyPair as _, RSA_PKCS1_SHA256};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;

use crate::error::DkimError;

const MAX_BITS: usize = 4096;
const PEM_LINE_LENGTH: usize = 64;
const PKCS8_LABEL: &str = "PRIVATE KEY";
const PKCS1_LABEL: &str = "RSA PRIVATE KEY";
const COMPANION_LABEL: &[u8] = b"EggMail.Dkim.Ed25519.v1";
const ED25519_BITS: usize = 256;

#[derive(Clone)]
pub struct SigningKey(Arc<KeyPair>);

#[derive(Clone)]
pub struct CompanionKey(Arc<Ed25519KeyPair>);

#[derive(Clone)]
pub(crate) enum AnyKey {
    Rsa(SigningKey),
    Ed25519(CompanionKey),
}

impl SigningKey {
    pub fn generate() -> Result<Self, DkimError> {
        KeyPair::generate(KeySize::Rsa2048).map_err(|_| DkimError::UnusableKey).and_then(Self::checked)
    }

    pub fn from_der(encoded: &[u8]) -> Result<Self, DkimError> {
        KeyPair::from_pkcs8(encoded)
            .or_else(|_| KeyPair::from_der(encoded))
            .map_err(|_| DkimError::UnusableKey)
            .and_then(Self::checked)
    }

    pub fn from_pem(text: &str) -> Result<Self, DkimError> {
        [PKCS8_LABEL, PKCS1_LABEL]
            .iter()
            .find_map(|label| pem_content(text, label))
            .ok_or(DkimError::UnusableKey)
            .and_then(|encoded| Self::from_der(&encoded))
    }

    fn checked(key: KeyPair) -> Result<Self, DkimError> {
        let key = Self(Arc::new(key));
        if key.bits() <= MAX_BITS { Ok(key) } else { Err(DkimError::UnusableKey) }
    }

    pub fn bits(&self) -> usize {
        self.0.public_modulus_len() * 8
    }

    pub fn to_der(&self) -> Result<Vec<u8>, DkimError> {
        let encoded: Pkcs8V1Der<'static> = self.0.as_der().map_err(|_| DkimError::UnusableKey)?;
        Ok(encoded.as_ref().to_vec())
    }

    pub fn to_pem(&self) -> Result<String, DkimError> {
        let encoded = STANDARD.encode(self.to_der()?);
        let mut text = format!("-----BEGIN {PKCS8_LABEL}-----\n");
        let mut rest = encoded.as_str();
        while !rest.is_empty() {
            let (line, after) = rest.split_at(rest.len().min(PEM_LINE_LENGTH));
            text.push_str(line);
            text.push('\n');
            rest = after;
        }

        text.push_str(&format!("-----END {PKCS8_LABEL}-----\n"));
        Ok(text)
    }

    pub fn public_key(&self) -> Result<Vec<u8>, DkimError> {
        let encoded: PublicKeyX509Der<'static> = self.0.public_key().as_der().map_err(|_| DkimError::UnusableKey)?;
        Ok(encoded.as_ref().to_vec())
    }

    pub fn public_key_base64(&self) -> Result<String, DkimError> {
        self.public_key().map(|encoded| STANDARD.encode(encoded))
    }

    pub fn sign(&self, digest: &Digest) -> Result<Vec<u8>, DkimError> {
        let mut signature = vec![0; self.0.public_modulus_len()];
        self.0.sign_digest(&RSA_PKCS1_SHA256, digest, &mut signature).map_err(|_| DkimError::SigningFailed)?;
        Ok(signature)
    }
}

impl CompanionKey {
    pub fn of(key: &SigningKey) -> Result<Self, DkimError> {
        let mut seed = Context::new(&SHA256);
        seed.update(COMPANION_LABEL);
        seed.update(&key.to_der()?);
        let pair = Ed25519KeyPair::from_seed_unchecked(seed.finish().as_ref()).map_err(|_| DkimError::UnusableKey)?;
        Ok(Self(Arc::new(pair)))
    }

    pub fn public_key_base64(&self) -> String {
        STANDARD.encode(self.0.public_key().as_ref())
    }
}

impl fmt::Debug for CompanionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "CompanionKey({ED25519_BITS} bits)")
    }
}

impl AnyKey {
    pub(crate) fn algorithm(&self) -> &'static str {
        match self {
            Self::Rsa(_) => "rsa-sha256",
            Self::Ed25519(_) => "ed25519-sha256",
        }
    }

    pub(crate) fn sign(&self, digest: &Digest) -> Result<Vec<u8>, DkimError> {
        match self {
            Self::Rsa(key) => key.sign(digest),
            Self::Ed25519(CompanionKey(pair)) => Ok(pair.sign(digest.as_ref()).as_ref().to_vec()),
        }
    }
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "SigningKey({} bits)", self.bits())
    }
}

fn pem_content(text: &str, label: &str) -> Option<Vec<u8>> {
    let (_, after) = text.split_once(&format!("-----BEGIN {label}-----"))?;
    let (content, _) = after.split_once(&format!("-----END {label}-----"))?;
    let encoded: String = content.split_ascii_whitespace().collect();
    STANDARD.decode(encoded).ok()
}
