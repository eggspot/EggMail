use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use aws_lc_rs::digest::Digest;
use eggmail_dkim::canonicalization::LineEnding;
use eggmail_dkim::hashing::{BodyHash, Sha256Sink};
use eggmail_dkim::header_fields::HeaderFields;
use eggmail_dkim::published_key::{KeySizeLimits, PublishedKey, VerificationKey};
use eggmail_dkim::signature::SignatureAlgorithm;
use eggmail_dkim::{Canonicalization, dns_record};
use eggmail_dns::DnsResolver;

use crate::arc::chain::{ArcSet, fields_of, read_chain, seal_hash};
use crate::arc::headers::{ArcHeaderKind, SigningTags};
use crate::arc::result::{ArcChainResult, ArcChainStatus, ArcFailure};
use crate::arc::{ALGORITHM, MAX_HEADER_LENGTH, MAX_INSTANCE};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcValidatorOptions {
    pub max_instances: usize,
    pub max_header_count: usize,
    pub max_header_length: usize,
    pub max_key_lookups: usize,
    pub key_size_limits: KeySizeLimits,
    pub finds_oldest_pass: bool,
}

pub struct ArcValidator {
    dns: Arc<dyn DnsResolver>,
    options: ArcValidatorOptions,
}

struct BrokenLink {
    instance: usize,
    failure: ArcFailure,
    reason: Cow<'static, str>,
}

struct KeyCache<'v> {
    dns: &'v dyn DnsResolver,
    options: &'v ArcValidatorOptions,
    keys: HashMap<String, PublishedKey>,
}

struct CheckedMessage<'h, 'm> {
    headers: &'h HeaderFields<'m>,
    sets: &'h [ArcSet],
    simple_body_hash: Option<Digest>,
    relaxed_body_hash: Option<Digest>,
}

impl Default for ArcValidatorOptions {
    fn default() -> Self {
        Self {
            max_instances: MAX_INSTANCE,
            max_header_count: 1024,
            max_header_length: MAX_HEADER_LENGTH,
            max_key_lookups: 25,
            key_size_limits: KeySizeLimits { min_bits: 1024, max_bits: 4096 },
            finds_oldest_pass: true,
        }
    }
}

impl ArcValidator {
    pub fn new(dns: Arc<dyn DnsResolver>, options: ArcValidatorOptions) -> Self {
        Self { dns, options }
    }

    pub async fn validate(&self, message: &[u8]) -> ArcChainResult {
        let Ok(headers) = HeaderFields::parse(message, self.options.max_header_count) else {
            return ArcChainResult::failed(ArcFailure::TooManyHeaders, "message has too many header fields");
        };
        let sets = match read_chain(&headers, self.options.max_header_length, self.options.max_instances) {
            Ok(sets) if sets.is_empty() => return ArcChainResult::without_sets(),
            Ok(sets) => sets,
            Err(result) => return result,
        };
        let outcome = self.check(&headers, &sets).await;
        let result = match outcome {
            Ok(oldest_passing_instance) => ArcChainResult {
                status: ArcChainStatus::Pass,
                reason: "ARC chain verified".into(),
                oldest_passing_instance,
                ..ArcChainResult::default()
            },
            Err(link) => ArcChainResult {
                failed_instance: Some(link.instance),
                ..ArcChainResult::failed(link.failure, link.reason)
            },
        };
        ArcChainResult {
            instance_count: sets.len(),
            seal_domains: sets.iter().map(|set| set.seal.header.signing.domain.clone()).collect(),
            ..result
        }
    }

    async fn check(&self, headers: &HeaderFields<'_>, sets: &[ArcSet]) -> Result<Option<usize>, BrokenLink> {
        check_structure(sets)?;
        let mut keys = KeyCache { dns: self.dns.as_ref(), options: &self.options, keys: HashMap::new() };
        let mut message = CheckedMessage { headers, sets, simple_body_hash: None, relaxed_body_hash: None };
        let newest = sets.len();
        message.check_signature(newest, &mut keys).await?;
        for instance in (1..=newest).rev() {
            message.check_seal(instance, &mut keys).await?;
        }

        if !self.options.finds_oldest_pass {
            return Ok(None);
        }

        for instance in 1..newest {
            if message.check_signature(instance, &mut keys).await.is_ok() {
                return Ok(Some(instance));
            }
        }

        Ok(Some(newest))
    }
}

impl KeyCache<'_> {
    async fn find(&mut self, signing: &SigningTags, kind: ArcHeaderKind) -> Result<&VerificationKey, BrokenLink> {
        let broken = |failure: ArcFailure, reason: &str| BrokenLink {
            instance: signing.instance,
            failure,
            reason: format!("{} key: {reason}", kind.name()).into(),
        };
        let max_lookups = self.options.max_key_lookups;
        let is_full = self.keys.len() >= max_lookups;
        let published = match self.keys.entry(dns_record::name(&signing.domain, &signing.selector)) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(_) if is_full => {
                let reason = format!("more than {max_lookups} distinct key lookups");
                return Err(broken(ArcFailure::TooManyKeyLookups, &reason));
            }
            Entry::Vacant(missing) => {
                let published = PublishedKey::find(self.dns, missing.key(), self.options.key_size_limits).await;
                missing.insert(published)
            }
        };
        published
            .key_for(SignatureAlgorithm::Rsa)
            .map_err(|rejection| broken(ArcFailure::UnusableKey(rejection.failure), &rejection.reason))
    }
}

impl CheckedMessage<'_, '_> {
    async fn check_signature(&mut self, instance: usize, keys: &mut KeyCache<'_>) -> Result<(), BrokenLink> {
        let signature = &self.sets[instance - 1].message_signature;
        let header = &signature.header;
        let key = keys.find(&header.signing, ArcHeaderKind::MessageSignature).await?;
        if self.body_hash(header.body_canonicalization).as_ref() != header.body_hash {
            let reason = "ARC-Message-Signature body hash did not verify".into();
            return Err(BrokenLink { instance, failure: ArcFailure::BodyHashMismatch, reason });
        }

        let mut hash = Sha256Sink::default();
        let names = header.signed_headers.iter().map(String::as_str);
        for field in self.headers.select_signed(names, Some(signature.index)) {
            header.header_canonicalization.write_header(field.raw(), LineEnding::Crlf, &mut hash);
        }

        let field = self.headers.fields()[signature.index];
        let unsigned = field.without_line_ending_and(&header.signing.signature_range);
        header.header_canonicalization.write_header(&unsigned, LineEnding::None, &mut hash);
        key.verify(&hash.finish(), &header.signing.signature).map_err(|_| BrokenLink {
            instance,
            failure: ArcFailure::MessageSignatureMismatch,
            reason: "ARC-Message-Signature did not verify".into(),
        })
    }

    async fn check_seal(&self, instance: usize, keys: &mut KeyCache<'_>) -> Result<(), BrokenLink> {
        let sets = &self.sets[..instance];
        let seal = &sets[instance - 1].seal;
        let signing = &seal.header.signing;
        let key = keys.find(signing, ArcHeaderKind::Seal).await?;
        let covered = fields_of(self.headers, sets).take(ArcHeaderKind::ALL.len() * instance - 1);
        let unsigned = self.headers.fields()[seal.index].without_line_ending_and(&signing.signature_range);
        key.verify(&seal_hash(covered, &unsigned), &signing.signature).map_err(|_| BrokenLink {
            instance,
            failure: ArcFailure::SealMismatch,
            reason: "ARC-Seal did not verify".into(),
        })
    }

    fn body_hash(&mut self, canonicalization: Canonicalization) -> Digest {
        let known = match canonicalization {
            Canonicalization::Simple => &mut self.simple_body_hash,
            Canonicalization::Relaxed => &mut self.relaxed_body_hash,
        };
        *known.get_or_insert_with(|| BodyHash::of(self.headers.body(), canonicalization, None).digest)
    }
}

fn check_structure(sets: &[ArcSet]) -> Result<(), BrokenLink> {
    for (index, set) in sets.iter().enumerate() {
        let broken =
            |failure: ArcFailure, reason: Cow<'static, str>| BrokenLink { instance: index + 1, failure, reason };
        let status = set.seal.header.chain_status;
        if index == 0 && status != ArcChainStatus::None {
            let reason = "the first ARC-Seal must have cv=none".into();
            return Err(broken(ArcFailure::InvalidChainValidationStatus, reason));
        }

        if index > 0 && status == ArcChainStatus::None {
            let reason = "cv=none is only allowed in the first ARC-Seal".into();
            return Err(broken(ArcFailure::InvalidChainValidationStatus, reason));
        }

        let algorithms = [
            (ArcHeaderKind::Seal, &set.seal.header.signing.algorithm),
            (ArcHeaderKind::MessageSignature, &set.message_signature.header.signing.algorithm),
        ];
        if let Some((kind, algorithm)) = algorithms.into_iter().find(|(_, algorithm)| *algorithm != ALGORITHM) {
            let reason = format!("{} algorithm {algorithm:.32} is not supported ({ALGORITHM} only)", kind.name());
            return Err(broken(ArcFailure::UnsupportedAlgorithm, reason.into()));
        }
    }

    match sets.iter().position(|set| set.seal.header.chain_status == ArcChainStatus::Fail) {
        Some(index) => Err(BrokenLink {
            instance: index + 1,
            failure: ArcFailure::ChainFailedUpstream,
            reason: "an earlier hop recorded cv=fail".into(),
        }),
        None => Ok(()),
    }
}
