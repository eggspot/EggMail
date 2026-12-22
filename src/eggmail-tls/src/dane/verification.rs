use eggmail_dns::TlsaRecord;
use time::OffsetDateTime;

use super::{
    MATCHING_EXACT, SELECTOR_CERTIFICATE, USAGE_DANE_AUTHORITY, USAGE_DANE_END_ENTITY, matches, why_unusable,
};
use crate::certificate::Certificate;
use crate::failure::TlsFailure;

const MAX_CHAIN_CERTIFICATES: usize = 16;
const MAX_PATH_LENGTH: usize = 9;
const MAX_SIGNATURE_CHECKS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaneMatch {
    pub usage: u8,
    pub selector: u8,
    pub matching_type: u8,
    pub certificate_subject: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DaneVerification {
    pub result: Result<DaneMatch, TlsFailure>,
    pub notes: Vec<String>,
}

pub fn verify(
    records: &[TlsaRecord],
    leaf: &Certificate,
    presented: &[Certificate],
    reference_names: &[String],
    now: OffsetDateTime,
) -> DaneVerification {
    let mut notes: Vec<String> = records.iter().filter_map(why_unusable).collect();
    let usable: Vec<&TlsaRecord> = records.iter().filter(|record| why_unusable(record).is_none()).collect();
    let result = if usable.is_empty() {
        notes.push("no usable TLSA records".to_owned());
        Err(TlsFailure::TlsaInvalid)
    } else {
        verify_usable(&usable, leaf, presented, reference_names, now, &mut notes)
    };
    DaneVerification { result, notes }
}

fn verify_usable(
    records: &[&TlsaRecord],
    leaf: &Certificate,
    presented: &[Certificate],
    reference_names: &[String],
    now: OffsetDateTime,
    notes: &mut Vec<String>,
) -> Result<DaneMatch, TlsFailure> {
    let end_entity = records.iter().find(|record| record.usage == USAGE_DANE_END_ENTITY && matches(leaf, record));
    if let Some(record) = end_entity {
        notes.push("DANE-EE matched; name and validity are not checked (RFC 7672 section 3.1.1)".to_owned());
        return Ok(matched(record, leaf));
    }

    let candidates = distinct_issuers(leaf, presented);
    let mut failure = TlsFailure::ValidationFailure;
    let mut is_anchored = false;
    for record in records.iter().filter(|record| record.usage == USAGE_DANE_AUTHORITY) {
        let Some(path) = AnchorSearch::new(record, &candidates).path_from(leaf) else {
            continue;
        };
        is_anchored = true;
        if !reference_names.iter().any(|name| leaf.is_for_host(name)) {
            notes.push("DANE-TA chain anchored but the certificate does not match the MX name".to_owned());
            failure = TlsFailure::CertificateHostMismatch;
        } else if !path.below_anchor().iter().all(|certificate| certificate.is_valid_at(now)) {
            notes.push("DANE-TA chain anchored but a certificate is expired or not yet valid".to_owned());
            failure = TlsFailure::CertificateExpired;
        } else {
            notes.push("DANE-TA chain verified".to_owned());
            return Ok(matched(record, path.presented_anchor().unwrap_or(leaf)));
        }
    }

    if !is_anchored {
        notes.push("no TLSA record matched the presented certificate chain".to_owned());
    }

    Err(failure)
}

fn matched(record: &TlsaRecord, certificate: &Certificate) -> DaneMatch {
    DaneMatch {
        usage: record.usage,
        selector: record.selector,
        matching_type: record.matching_type,
        certificate_subject: certificate.subject(),
    }
}

fn distinct_issuers<'c>(leaf: &Certificate, presented: &'c [Certificate]) -> Vec<&'c Certificate> {
    let mut distinct: Vec<&Certificate> = Vec::new();
    for certificate in presented {
        if distinct.len() == MAX_CHAIN_CERTIFICATES {
            break;
        }

        if certificate != leaf && !distinct.contains(&certificate) {
            distinct.push(certificate);
        }
    }

    distinct
}

struct AnchoredPath<'c> {
    certificates: Vec<&'c Certificate>,
    is_anchor_presented: bool,
}

impl<'c> AnchoredPath<'c> {
    fn presented_anchor(&self) -> Option<&'c Certificate> {
        self.certificates.last().copied().filter(|_| self.is_anchor_presented)
    }

    fn below_anchor(&self) -> &[&'c Certificate] {
        match self.certificates.as_slice() {
            [below @ .., _] if self.is_anchor_presented && !below.is_empty() => below,
            all => all,
        }
    }
}

enum PublishedAnchor {
    Certificate(Box<Certificate>),
    PublicKey(Vec<u8>),
}

impl PublishedAnchor {
    fn in_record(record: &TlsaRecord) -> Option<Self> {
        match (record.matching_type, record.selector) {
            (MATCHING_EXACT, SELECTOR_CERTIFICATE) => Certificate::parse(&record.data)
                .filter(Certificate::is_authority)
                .map(|certificate| Self::Certificate(Box::new(certificate))),
            (MATCHING_EXACT, _) => Some(Self::PublicKey(record.data.clone())),
            _ => None,
        }
    }

    fn has_issued(&self, certificate: &Certificate) -> bool {
        match self {
            Self::Certificate(anchor) => {
                certificate.is_issued_in_the_name_of(anchor) && certificate.is_signed_by(anchor.public_key_info())
            }
            Self::PublicKey(public_key_info) => certificate.is_signed_by(public_key_info),
        }
    }
}

struct AnchorSearch<'s, 'c> {
    record: &'s TlsaRecord,
    published: Option<PublishedAnchor>,
    candidates: &'s [&'c Certificate],
    signature_checks_left: usize,
}

impl<'s, 'c> AnchorSearch<'s, 'c> {
    fn new(record: &'s TlsaRecord, candidates: &'s [&'c Certificate]) -> Self {
        let published = PublishedAnchor::in_record(record);
        Self { record, published, candidates, signature_checks_left: MAX_SIGNATURE_CHECKS }
    }

    fn path_from(mut self, leaf: &'c Certificate) -> Option<AnchoredPath<'c>> {
        let mut certificates = vec![leaf];
        let is_anchor_presented = self.extend(&mut certificates)?;
        Some(AnchoredPath { certificates, is_anchor_presented })
    }

    fn extend(&mut self, path: &mut Vec<&'c Certificate>) -> Option<bool> {
        let current = *path.last()?;
        if matches(current, self.record) {
            return Some(true);
        }

        if self.published.as_ref().is_some_and(|anchor| anchor.has_issued(current)) {
            return Some(false);
        }

        if path.len() == MAX_PATH_LENGTH {
            return None;
        }

        for issuer in self.candidates {
            let is_possible_issuer =
                current.is_issued_in_the_name_of(issuer) && issuer.is_authority() && !path.contains(issuer);
            if !is_possible_issuer {
                continue;
            }

            self.signature_checks_left = self.signature_checks_left.checked_sub(1)?;
            if current.is_signed_by(issuer.public_key_info()) {
                path.push(issuer);
                if let Some(is_anchor_presented) = self.extend(path) {
                    return Some(is_anchor_presented);
                }

                path.pop();
            }
        }

        None
    }
}
