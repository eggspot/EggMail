use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::Clock;
use eggmail_dns::DnsResolver;

use crate::canonicalization::{Canonicalization, LineEnding};
use crate::hashing::{BodyHash, Sha256Sink};
use crate::header_fields::{HeaderField, HeaderFields};
use crate::published_key::{KeySizeLimits, PublishedKey};
use crate::result::{DkimFailure, DkimResult, DkimStatus, Rejection};
use crate::signature::Signature;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifierOptions {
    pub clock_skew: Duration,
    pub max_verified_signatures: usize,
    pub max_header_count: usize,
    pub max_signature_header_length: usize,
    pub min_key_bits: u32,
    pub weak_key_below_bits: u32,
    pub max_key_bits: u32,
    pub rejects_body_length_limit: bool,
}

impl Default for VerifierOptions {
    fn default() -> Self {
        Self {
            clock_skew: Duration::from_secs(5 * 60),
            max_verified_signatures: 5,
            max_header_count: 1024,
            max_signature_header_length: 16 * 1024,
            min_key_bits: 1024,
            weak_key_below_bits: 2048,
            max_key_bits: 4096,
            rejects_body_length_limit: false,
        }
    }
}

pub struct DkimVerifier {
    dns: Arc<dyn DnsResolver>,
    clock: Arc<dyn Clock>,
    options: VerifierOptions,
}

struct CheckedMessage<'a> {
    headers: HeaderFields<'a>,
    body_hashes: Vec<(Canonicalization, Option<u64>, BodyHash)>,
    keys: HashMap<String, PublishedKey>,
}

impl DkimVerifier {
    pub fn new(dns: Arc<dyn DnsResolver>, clock: Arc<dyn Clock>, options: VerifierOptions) -> Self {
        Self { dns, clock, options }
    }

    pub async fn verify(&self, message: &[u8]) -> Vec<DkimResult> {
        let Ok(headers) = HeaderFields::parse(message, self.options.max_header_count) else {
            let reason = "message has too many header fields";
            return vec![Rejection::neutral(DkimFailure::TooManyHeaders, reason).into()];
        };
        let signature_indexes: Vec<usize> = headers
            .fields()
            .iter()
            .enumerate()
            .filter(|(_, field)| field.is_named("DKIM-Signature"))
            .map(|(index, _)| index)
            .collect();
        if signature_indexes.is_empty() {
            let reason = "message is not signed";
            return vec![Rejection::new(DkimStatus::None, DkimFailure::NoSignature, reason).into()];
        }

        let mut message = CheckedMessage { headers, body_hashes: Vec::new(), keys: HashMap::new() };
        let mut results = Vec::with_capacity(signature_indexes.len());
        for (count, index) in signature_indexes.into_iter().enumerate() {
            results.push(if count < self.options.max_verified_signatures {
                self.verify_signature(&mut message, index).await
            } else {
                let limit = self.options.max_verified_signatures;
                let reason = format!("signature not verified: more than {limit} signatures");
                Rejection::neutral(DkimFailure::SignatureLimitExceeded, reason).into()
            });
        }

        results
    }

    async fn verify_signature(&self, message: &mut CheckedMessage<'_>, index: usize) -> DkimResult {
        let mut result = DkimResult::default();
        match self.check(message, index, &mut result).await {
            Ok(()) => result.passed(),
            Err(rejection) => result.rejected(rejection),
        }
    }

    async fn check(
        &self,
        message: &mut CheckedMessage<'_>,
        index: usize,
        result: &mut DkimResult,
    ) -> Result<(), Rejection> {
        let field = message.headers.fields()[index];
        let signature = self.read_signature(&field, result)?;
        let published = match message.keys.entry(signature.key_name.clone()) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(missing) => {
                let limits =
                    KeySizeLimits { min_bits: self.options.min_key_bits, max_bits: self.options.max_key_bits };
                let published = PublishedKey::find(self.dns.as_ref(), &signature.key_name, limits).await;
                missing.insert(published)
            }
        };
        result.has_testing_key = published.is_testing;
        result.key_bits = published.bits;
        result.has_weak_key = published.bits.is_some_and(|bits| bits < self.options.weak_key_below_bits);
        let key = published.key.as_ref().map_err(Clone::clone)?;
        if published.requires_exact_identity && !signature.is_identity_domain_exact {
            let reason = "key record requires i= to match d= exactly (t=s)";
            return Err(Rejection::fail(DkimFailure::InvalidIdentity, reason));
        }

        check_body(&message.headers, &mut message.body_hashes, &signature, result)?;
        result.are_all_from_headers_signed = message.headers.count_of("From")
            <= signature.signed_headers.iter().filter(|name| *name == "from").count();
        let digest = header_hash(&message.headers, index, &signature).finish();
        key.verify_digest_sig(&digest, &signature.signature)
            .map_err(|_| Rejection::fail(DkimFailure::SignatureMismatch, "signature did not verify"))
    }

    fn read_signature(&self, field: &HeaderField<'_>, result: &mut DkimResult) -> Result<Signature, Rejection> {
        let max_length = self.options.max_signature_header_length;
        let signature =
            Signature::parse(field.without_line_ending(), field.value_start(), max_length, result)?;
        if self.options.rejects_body_length_limit && signature.body_length.is_some() {
            let reason = "signatures with l= are rejected by policy";
            return Err(Rejection::fail(DkimFailure::BodyLengthRejected, reason));
        }

        let now = u64::try_from(self.clock.now().unix_timestamp()).unwrap_or(0);
        if signature.expiration.is_some_and(|expiration| now > expiration + self.options.clock_skew.as_secs()) {
            return Err(Rejection::fail(DkimFailure::Expired, "signature expired"));
        }

        Ok(signature)
    }
}

fn check_body(
    headers: &HeaderFields<'_>,
    body_hashes: &mut Vec<(Canonicalization, Option<u64>, BodyHash)>,
    signature: &Signature,
    result: &mut DkimResult,
) -> Result<(), Rejection> {
    let (canonicalization, limit) = (signature.body_canonicalization, signature.body_length);
    let known = body_hashes.iter().find(|(known, known_limit, _)| *known == canonicalization && *known_limit == limit);
    let hash = match known {
        Some((_, _, hash)) => *hash,
        None => {
            let hash = BodyHash::of(headers.body(), canonicalization, limit);
            body_hashes.push((canonicalization, limit, hash));
            hash
        }
    };
    if limit.is_some_and(|limit| limit > hash.canonical_length) {
        return Err(Rejection::fail(DkimFailure::BodyHashMismatch, "l= is larger than the body"));
    }

    result.is_body_partially_signed = limit.is_some_and(|limit| limit < hash.canonical_length);
    if hash.digest.as_ref() == signature.body_hash {
        Ok(())
    } else {
        Err(Rejection::fail(DkimFailure::BodyHashMismatch, "body hash did not verify"))
    }
}

fn header_hash(headers: &HeaderFields<'_>, signature_index: usize, signature: &Signature) -> Sha256Sink {
    let canonicalization = signature.header_canonicalization;
    let mut hash = Sha256Sink::default();
    let names = signature.signed_headers.iter().map(String::as_str);
    for field in headers.select_signed(names, Some(signature_index)) {
        canonicalization.write_header(field.raw(), LineEnding::Crlf, &mut hash);
    }

    let unsigned = headers.fields()[signature_index].without_line_ending_and(&signature.signature_range);
    canonicalization.write_header(&unsigned, LineEnding::None, &mut hash);
    hash
}
