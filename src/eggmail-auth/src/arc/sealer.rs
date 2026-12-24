use std::error::Error;
use std::fmt;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::Clock;
use eggmail_dkim::header_fields::HeaderFields;
use eggmail_dkim::signature_writer::SignatureWriter;
use eggmail_dkim::signer::{DEFAULT_SIGNED_HEADERS, MAX_HEADER_COUNT, SIGNATURE_START_ROOM};
use eggmail_dkim::{DkimError, DkimSigner, SignerOptions, SigningKey};

use crate::arc::chain::{ArcSet, fields_of, find_newest_instance, read_chain, seal_hash};
use crate::arc::headers::ArcHeaderKind;
use crate::arc::result::{ArcChainResult, ArcChainStatus};
use crate::arc::{ALGORITHM, MAX_INSTANCE};
use crate::authentication_results::AuthenticationResults;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArcSealerOptions {
    pub domain: String,
    pub selector: String,
    pub signed_headers: Vec<String>,
    pub oversigns: bool,
}

#[derive(Clone)]
pub struct ArcSealer {
    signer: DkimSigner,
    key: SigningKey,
    clock: Arc<dyn Clock>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SealOutcome {
    Sealed { instance: usize, chain_status: ArcChainStatus, headers: Vec<u8> },
    NotSealed(NotSealedReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotSealedReason {
    ChainAlreadyMarkedFailed,
    InstanceLimitReached,
    UnreadableInstance,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ArcSealError {
    MissingAuthservId,
    ChainMismatch,
    Signing(DkimError),
}

struct NextSet {
    instance: usize,
    chain_status: ArcChainStatus,
    covered_sets: Vec<ArcSet>,
}

enum NoNextSet {
    Refused(NotSealedReason),
    ChainMismatch,
}

impl ArcSealerOptions {
    pub fn new(domain: &str, selector: &str) -> Self {
        let signed_headers = DEFAULT_SIGNED_HEADERS.into_iter().chain(["DKIM-Signature"]);
        Self {
            domain: domain.to_owned(),
            selector: selector.to_owned(),
            signed_headers: signed_headers.map(str::to_owned).collect(),
            oversigns: false,
        }
    }
}

impl ArcSealer {
    pub fn new(options: ArcSealerOptions, key: SigningKey, clock: Arc<dyn Clock>) -> Result<Self, DkimError> {
        let is_arc_header = |name: &&String| name.trim().to_ascii_lowercase().starts_with("arc-");
        if let Some(name) = options.signed_headers.iter().find(is_arc_header) {
            return Err(DkimError::InvalidHeaderName(name.clone()));
        }

        let signer_options = SignerOptions {
            signed_headers: options.signed_headers.iter().map(|name| name.to_ascii_lowercase()).collect(),
            oversigns: options.oversigns,
            ..SignerOptions::new(&options.domain, &options.selector)
        };
        Ok(Self { signer: DkimSigner::new(signer_options, key.clone(), Arc::clone(&clock))?, key, clock })
    }

    pub fn domain(&self) -> &str {
        self.signer.domain()
    }

    pub fn selector(&self) -> &str {
        self.signer.selector()
    }

    pub fn seal(
        &self,
        message: &[u8],
        results: &AuthenticationResults,
        incoming_chain: &ArcChainResult,
    ) -> Result<SealOutcome, ArcSealError> {
        if results.authserv_id.is_empty() {
            return Err(ArcSealError::MissingAuthservId);
        }

        let headers = HeaderFields::parse(message, MAX_HEADER_COUNT).map_err(|_| DkimError::TooManyHeaders)?;
        let next = match next_set(&headers, incoming_chain) {
            Ok(next) => next,
            Err(NoNextSet::Refused(reason)) => return Ok(SealOutcome::NotSealed(reason)),
            Err(NoNextSet::ChainMismatch) => return Err(ArcSealError::ChainMismatch),
        };
        let results_field = results_field(next.instance, results);
        let first_tag = format!("i={};", next.instance);
        let signature_field =
            self.signer.signature_field(&headers, ArcHeaderKind::MessageSignature.name(), &first_tag)?;
        let seal_field = self.seal_field(&headers, &next, &results_field, &signature_field)?;
        Ok(SealOutcome::Sealed {
            instance: next.instance,
            chain_status: next.chain_status,
            headers: [seal_field, signature_field, results_field].concat(),
        })
    }

    fn seal_field(
        &self,
        headers: &HeaderFields<'_>,
        next: &NextSet,
        results_field: &[u8],
        signature_field: &[u8],
    ) -> Result<Vec<u8>, DkimError> {
        let mut writer = SignatureWriter::starting_with(ArcHeaderKind::Seal.name());
        writer.token(&format!("i={};", next.instance));
        writer.token(&format!("a={ALGORITHM};"));
        writer.token(&format!("cv={};", next.chain_status.name()));
        writer.token(&format!("d={};", self.domain()));
        writer.token(&format!("s={};", self.selector()));
        writer.token(&format!("t={};", self.clock.now().unix_timestamp()));
        writer.token_with_room_after("b=", SIGNATURE_START_ROOM);
        let covered = fields_of(headers, &next.covered_sets).chain([results_field, signature_field]);
        let signature = self.key.sign(&seal_hash(covered, writer.as_bytes()))?;
        writer.base64(&STANDARD.encode(signature));
        Ok(writer.finish())
    }
}

fn next_set(headers: &HeaderFields<'_>, incoming_chain: &ArcChainResult) -> Result<NextSet, NoNextSet> {
    match incoming_chain.status {
        ArcChainStatus::None => match find_newest_instance(headers) {
            Some(newest) if newest.number == 0 => Ok(NextSet::covering(Vec::new(), ArcChainStatus::None)),
            _ => Err(NoNextSet::ChainMismatch),
        },
        ArcChainStatus::Pass => {
            let sets = read_chain(headers, usize::MAX, MAX_INSTANCE).map_err(|_| NoNextSet::ChainMismatch)?;
            if sets.is_empty() || sets.len() != incoming_chain.instance_count {
                Err(NoNextSet::ChainMismatch)
            } else if sets.len() >= MAX_INSTANCE {
                Err(NoNextSet::Refused(NotSealedReason::InstanceLimitReached))
            } else {
                Ok(NextSet::covering(sets, ArcChainStatus::Pass))
            }
        }
        ArcChainStatus::Fail => next_after_failure(headers).map_err(NoNextSet::Refused),
    }
}

fn next_after_failure(headers: &HeaderFields<'_>) -> Result<NextSet, NotSealedReason> {
    let newest = find_newest_instance(headers).ok_or(NotSealedReason::UnreadableInstance)?;
    if newest.seal_status == Some(ArcChainStatus::Fail) {
        return Err(NotSealedReason::ChainAlreadyMarkedFailed);
    }

    if newest.number >= MAX_INSTANCE {
        return Err(NotSealedReason::InstanceLimitReached);
    }

    Ok(NextSet { instance: newest.number + 1, chain_status: ArcChainStatus::Fail, covered_sets: Vec::new() })
}

impl NextSet {
    fn covering(covered_sets: Vec<ArcSet>, chain_status: ArcChainStatus) -> Self {
        Self { instance: covered_sets.len() + 1, chain_status, covered_sets }
    }
}

fn results_field(instance: usize, results: &AuthenticationResults) -> Vec<u8> {
    let mut writer = SignatureWriter::starting_with(ArcHeaderKind::AuthenticationResults.name());
    writer.token(&format!("i={instance};"));
    for word in results.words() {
        writer.token(&word);
    }

    writer.finish()
}

impl fmt::Display for NotSealedReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ChainAlreadyMarkedFailed => f.write_str("the newest ARC-Seal already says cv=fail"),
            Self::InstanceLimitReached => {
                write!(f, "the chain already has the maximum of {MAX_INSTANCE} ARC sets")
            }
            Self::UnreadableInstance => {
                f.write_str("the instance number of an ARC header cannot be read, so the next instance is unknown")
            }
        }
    }
}

impl From<DkimError> for ArcSealError {
    fn from(error: DkimError) -> Self {
        Self::Signing(error)
    }
}

impl fmt::Display for ArcSealError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingAuthservId => f.write_str("the authentication results name no authserv-id"),
            Self::ChainMismatch => f.write_str("the chain result does not match the ARC headers of the message"),
            Self::Signing(error) => error.fmt(f),
        }
    }
}

impl Error for ArcSealError {}
