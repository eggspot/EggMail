use aws_lc_rs::rsa::PublicKey;
use aws_lc_rs::signature::{ParsedPublicKey, RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY, RsaParameters};
use eggmail_dns::{DnsResolver, RecordType};

use crate::key_record::KeyRecord;
use crate::result::{DkimFailure, Rejection};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeySizeLimits {
    pub min_bits: u32,
    pub max_bits: u32,
}

pub struct PublishedKey {
    pub is_testing: bool,
    pub requires_exact_identity: bool,
    pub bits: Option<u32>,
    pub key: Result<ParsedPublicKey, Rejection>,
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

async fn find_record(dns: &dyn DnsResolver, name: &str) -> Result<KeyRecord, Rejection> {
    let temporary = |reason: String| Rejection::temporary(DkimFailure::KeyDnsError, reason);
    let response = dns
        .query(name, RecordType::TXT)
        .await
        .map_err(|_| temporary("DNS lookup of the key failed".to_owned()))?;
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
        Some(error) => {
            Rejection::permanent(DkimFailure::MalformedKeyRecord, format!("malformed key record: {error}"))
        }
    })
}

fn usable_key(
    record: &KeyRecord,
    bits: Option<u32>,
    limits: KeySizeLimits,
) -> Result<ParsedPublicKey, Rejection> {
    if record.is_revoked() {
        return Err(Rejection::fail(DkimFailure::KeyRevoked, "key revoked"));
    }

    if record.key_type != "rsa" {
        let reason = format!("key type {} does not match rsa-sha256", record.key_type);
        return Err(Rejection::permanent(DkimFailure::KeyTypeMismatch, reason));
    }

    if !record.allows_sha256() || !record.allows_email() {
        let reason = "key record does not permit sha256 for email";
        return Err(Rejection::permanent(DkimFailure::KeyDoesNotPermit, reason));
    }

    let invalid = || Rejection::permanent(DkimFailure::MalformedKeyRecord, "invalid public key in key record");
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

    ParsedPublicKey::new(&RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY, &record.public_key).map_err(|_| invalid())
}

fn modulus_bits(record: &KeyRecord) -> Option<u32> {
    if record.key_type != "rsa" {
        return None;
    }

    let key = PublicKey::from_der(&record.public_key).ok()?;
    RsaParameters::public_modulus_len(key.as_ref()).ok()
}
