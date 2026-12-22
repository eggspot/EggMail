use std::collections::BTreeMap;

use aws_lc_rs::digest::Digest;
use eggmail_dkim::Canonicalization;
use eggmail_dkim::canonicalization::LineEnding;
use eggmail_dkim::hashing::Sha256Sink;
use eggmail_dkim::header_fields::{HeaderField, HeaderFields};
use eggmail_dkim::tag_values::without_whitespace;

use crate::arc::headers::{
    ArcHeaderKind, ArcMessageSignature, ArcResults, ArcSeal, InvalidArcHeader, instance_of, read_tags,
};
use crate::arc::result::{ArcChainResult, ArcChainStatus, ArcFailure};

pub(super) struct ArcSet {
    pub(super) results_index: usize,
    pub(super) message_signature: Located<ArcMessageSignature>,
    pub(super) seal: Located<ArcSeal>,
}

pub(super) struct Located<T> {
    pub(super) index: usize,
    pub(super) header: T,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct NewestInstance {
    pub(super) number: usize,
    pub(super) seal_status: Option<ArcChainStatus>,
}

#[derive(Default)]
struct PartialSet {
    results_index: Option<usize>,
    message_signature: Option<Located<ArcMessageSignature>>,
    seal: Option<Located<ArcSeal>>,
}

enum ArcHeader {
    Seal(ArcSeal),
    MessageSignature(ArcMessageSignature),
    Results(ArcResults),
}

impl ArcHeader {
    fn parse(kind: ArcHeaderKind, field: &HeaderField<'_>, max_length: usize) -> Result<Self, InvalidArcHeader> {
        let (text, value_start) = (field.without_line_ending(), field.value_start());
        match kind {
            ArcHeaderKind::Seal => ArcSeal::parse(text, value_start, max_length).map(Self::Seal),
            ArcHeaderKind::MessageSignature => {
                ArcMessageSignature::parse(text, value_start, max_length).map(Self::MessageSignature)
            }
            ArcHeaderKind::AuthenticationResults => {
                ArcResults::parse(text, value_start, max_length).map(Self::Results)
            }
        }
    }

    fn instance(&self) -> usize {
        match self {
            Self::Seal(seal) => seal.signing.instance,
            Self::MessageSignature(signature) => signature.signing.instance,
            Self::Results(results) => results.instance,
        }
    }
}

impl PartialSet {
    fn is_duplicate_after_adding(&mut self, index: usize, header: ArcHeader) -> bool {
        match header {
            ArcHeader::Seal(header) => self.seal.replace(Located { index, header }).is_some(),
            ArcHeader::MessageSignature(header) => {
                self.message_signature.replace(Located { index, header }).is_some()
            }
            ArcHeader::Results(_) => self.results_index.replace(index).is_some(),
        }
    }

    fn complete(self) -> Option<ArcSet> {
        Some(ArcSet {
            results_index: self.results_index?,
            message_signature: self.message_signature?,
            seal: self.seal?,
        })
    }
}

pub(super) fn read_chain(
    headers: &HeaderFields<'_>,
    max_header_length: usize,
    max_instances: usize,
) -> Result<Vec<ArcSet>, ArcChainResult> {
    let too_many_sets =
        || ArcChainResult::failed(ArcFailure::TooManyInstances, format!("more than {max_instances} ARC sets"));
    let mut sets: BTreeMap<usize, PartialSet> = BTreeMap::new();
    for (count, (index, field, kind)) in arc_fields(headers).enumerate() {
        if count == ArcHeaderKind::ALL.len() * max_instances {
            return Err(too_many_sets());
        }

        let header = ArcHeader::parse(kind, field, max_header_length).map_err(|invalid| {
            ArcChainResult::failed(invalid.failure, format!("{}: {}", kind.name(), invalid.reason))
        })?;
        let instance = header.instance();
        if instance > max_instances {
            return Err(too_many_sets());
        }

        if sets.entry(instance).or_default().is_duplicate_after_adding(index, header) {
            let reason = format!("{} appears more than once for instance {instance}", kind.name());
            let result = ArcChainResult::failed(ArcFailure::DuplicateInstance, reason);
            return Err(ArcChainResult { failed_instance: Some(instance), ..result });
        }
    }

    let instance_count = sets.last_key_value().map_or(0, |(instance, _)| *instance);
    let broken_at = |instance: usize, failure: ArcFailure, reason: String| ArcChainResult {
        failed_instance: Some(instance),
        instance_count,
        ..ArcChainResult::failed(failure, reason)
    };
    (1..=instance_count)
        .map(|instance| {
            let set = sets.remove(&instance).ok_or_else(|| {
                broken_at(instance, ArcFailure::InstanceGap, format!("instance {instance} is missing"))
            })?;
            set.complete().ok_or_else(|| {
                let [seal, signature, results] = ArcHeaderKind::ALL.map(ArcHeaderKind::name);
                let reason =
                    format!("instance {instance} does not have exactly one {seal}, {signature} and {results}");
                broken_at(instance, ArcFailure::IncompleteSet, reason)
            })
        })
        .collect()
}

pub(super) fn find_newest_instance(headers: &HeaderFields<'_>) -> Option<NewestInstance> {
    let mut newest = NewestInstance::default();
    for (_, field, kind) in arc_fields(headers) {
        let (number, seal_status) = read_instance(kind, field)?;
        if number > newest.number {
            newest = NewestInstance { number, seal_status: None };
        }

        if number == newest.number {
            newest.seal_status = seal_status.or(newest.seal_status);
        }
    }

    Some(newest)
}

pub(super) fn fields_of<'h>(
    headers: &'h HeaderFields<'_>,
    sets: &'h [ArcSet],
) -> impl Iterator<Item = &'h [u8]> {
    sets.iter()
        .flat_map(|set| [set.results_index, set.message_signature.index, set.seal.index])
        .map(|index| headers.fields()[index].raw())
}

pub(super) fn seal_hash<'f>(covered_fields: impl Iterator<Item = &'f [u8]>, unsigned_seal: &[u8]) -> Digest {
    let mut hash = Sha256Sink::default();
    for field in covered_fields {
        Canonicalization::Relaxed.write_header(field, LineEnding::Crlf, &mut hash);
    }

    Canonicalization::Relaxed.write_header(unsigned_seal, LineEnding::None, &mut hash);
    hash.finish()
}

fn arc_fields<'h, 'm>(
    headers: &'h HeaderFields<'m>,
) -> impl Iterator<Item = (usize, &'h HeaderField<'m>, ArcHeaderKind)> {
    headers.fields().iter().enumerate().filter_map(|(index, field)| Some((index, field, ArcHeaderKind::of(field)?)))
}

fn read_instance(kind: ArcHeaderKind, field: &HeaderField<'_>) -> Option<(usize, Option<ArcChainStatus>)> {
    let (text, value_start) = (field.without_line_ending(), field.value_start());
    if kind == ArcHeaderKind::AuthenticationResults {
        return ArcResults::parse(text, value_start, usize::MAX).ok().map(|results| (results.instance, None));
    }

    let tags = read_tags(text, value_start, usize::MAX).ok()?;
    let instance = instance_of(tags.value("i")?).ok()?;
    let seal_status = tags
        .value("cv")
        .filter(|_| kind == ArcHeaderKind::Seal)
        .and_then(|value| ArcChainStatus::parse(&without_whitespace(value)));
    Some((instance, seal_status))
}
