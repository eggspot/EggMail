use aws_lc_rs::digest::Digest;
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::rsa::PublicKey;
use aws_lc_rs::signature::{
    ED25519, ParsedPublicKey, RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY, RsaParameters, UnparsedPublicKey,
};
use eggmail_dns::{DnsResolver, RecordType};

use crate::key_record::KeyRecord;
use crate::result::{DkimFailure, Rejection};
use crate::signature::SignatureAlgorithm;

const RSA: &str = "rsa";
const ED25519_KEY_TYPE: &str = "ed25519";
const ED25519_KEY_BYTES: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySizeLimits {
    pub min_bits: u32,
    pub max_bits: u32,
}

pub struct PublishedKey {
    pub is_testing: bool,
    pub requires_exact_identity: bool,
    pub bits: Option<u32>,
    pub key: Result<VerificationKey, Rejection>,
}

#[derive(Clone)]
pub enum VerificationKey {
    Rsa(ParsedPublicKey),
    Ed25519(Vec<u8>),
}

impl VerificationKey {
    fn key_type(&self) -> &'static str {
        match self {
            Self::Rsa(_) => RSA,
            Self::Ed25519(_) => ED25519_KEY_TYPE,
        }
    }

    pub fn verify(&self, digest: &Digest, signature: &[u8]) -> Result<(), Unspecified> {
        match self {
            Self::Rsa(key) => key.verify_digest_sig(digest, signature),
            Self::Ed25519(key) => UnparsedPublicKey::new(&ED25519, key).verify(digest.as_ref(), signature),
        }
    }
}

impl SignatureAlgorithm {
    fn key_type(self) -> &'static str {
        match self {
            Self::Rsa => RSA,
            Self::Ed25519 => ED25519_KEY_TYPE,
        }
    }
}

impl PublishedKey {
    pub async fn find(dns: &dyn DnsResolver, name: &str, limits: KeySizeLimits) -> Self {
        match find_record(dns, name).await {
            Ok(record) => {
                let bits = modulus_bits(&record);
                Self {
                    is_testing: record.is_testing(),
                    requires_exact_identity: record.requires_exact_identity(),
                    bits,
                    key: usable_key(&record, bits, limits),
                }
            }
            Err(rejection) => {
                Self { is_testing: false, requires_exact_identity: false, bits: None, key: Err(rejection) }
            }
        }
    }
}

impl PublishedKey {
    pub fn key_for(&self, algorithm: SignatureAlgorithm) -> Result<&VerificationKey, Rejection> {
        let key = self.key.as_ref().map_err(Clone::clone)?;
        if key.key_type() == algorithm.key_type() {
            return Ok(key);
        }

        let reason = format!("key type {} does not match {}-sha256", key.key_type(), algorithm.key_type());
        Err(Rejection::permanent(DkimFailure::KeyTypeMismatch, reason))
    }
}

async fn find_record(dns: &dyn DnsResolver, name: &str) -> Result<KeyRecord, Rejection> {
    let temporary = |reason: String| Rejection::temporary(DkimFailure::KeyDnsError, reason);
    let response =
        dns.query(name, RecordType::TXT).await.map_err(|_| temporary("DNS lookup of the key failed".to_owned()))?;
    if response.is_missing_name() {
        return Err(Rejection::permanent(DkimFailure::KeyNotFound, "no key record found (NXDOMAIN)"));
    }

    if !response.is_success() {
        return Err(temporary(format!("DNS lookup of the key failed ({})", response.code)));
    }

    let mut first_error = None;
    for text in response.answers.iter().filter_map(|record| record.text()) {
        match KeyRecord::parse(text) {
            Ok(record) => return Ok(record),
            Err(error) => first_error = first_error.or(Some(error)),
        }
    }

    Err(match first_error {
        None => Rejection::permanent(DkimFailure::KeyNotFound, "no key record found"),
        Some(error) => Rejection::permanent(DkimFailure::MalformedKeyRecord, format!("malformed key record: {error}")),
    })
}

fn usable_key(record: &KeyRecord, bits: Option<u32>, limits: KeySizeLimits) -> Result<VerificationKey, Rejection> {
    if record.is_revoked() {
        return Err(Rejection::fail(DkimFailure::KeyRevoked, "key revoked"));
    }

    if ![RSA, ED25519_KEY_TYPE].contains(&record.key_type.as_str()) {
        let reason = format!("key type {} does not match rsa-sha256", record.key_type);
        return Err(Rejection::permanent(DkimFailure::KeyTypeMismatch, reason));
    }

    if !record.allows_sha256() || !record.allows_email() {
        let reason = "key record does not permit sha256 for email";
        return Err(Rejection::permanent(DkimFailure::KeyDoesNotPermit, reason));
    }

    let invalid = || Rejection::permanent(DkimFailure::MalformedKeyRecord, "invalid public key in key record");
    if record.key_type == ED25519_KEY_TYPE {
        let is_whole = record.public_key.len() == ED25519_KEY_BYTES;
        return if is_whole { Ok(VerificationKey::Ed25519(record.public_key.clone())) } else { Err(invalid()) };
    }

    let bits = bits.ok_or_else(invalid)?;
    let KeySizeLimits { min_bits, max_bits } = limits;
    if bits < min_bits {
        let reason = format!("key too small ({bits} bits, minimum {min_bits})");
        return Err(Rejection::fail(DkimFailure::KeyTooSmall, reason));
    }

    if bits > max_bits {
        let reason = format!("key too large ({bits} bits, maximum {max_bits})");
        return Err(Rejection::permanent(DkimFailure::KeyTooLarge, reason));
    }

    ParsedPublicKey::new(&RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY, &record.public_key)
        .map(VerificationKey::Rsa)
        .map_err(|_| invalid())
}

fn modulus_bits(record: &KeyRecord) -> Option<u32> {
    if record.key_type != RSA {
        return None;
    }

    let key = PublicKey::from_der(&record.public_key).ok()?;
    RsaParameters::public_modulus_len(key.as_ref()).ok()
}
