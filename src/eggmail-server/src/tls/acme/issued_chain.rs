use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_tls::Certificate;
use rcgen::{KeyPair, PublicKeyData};
use time::OffsetDateTime;

use super::LOG_SOURCE;
use super::error::AcmeError;
use crate::tls::acme_names;
use crate::tls::material::{certificates_in, pem_of};

pub(super) struct IssuedChain {
    pub(super) leaf: Certificate,
    pub(super) pem: String,
}

pub(super) fn arrange(
    pem: &str,
    names: &[String],
    key: &KeyPair,
    now: OffsetDateTime,
    log: &dyn MtaLog,
) -> Result<IssuedChain, AcmeError> {
    let received = read(pem)?;
    let public_key = key.subject_public_key_info();
    let leaf = received
        .iter()
        .find(|certificate| certificate.public_key_info() == public_key)
        .ok_or_else(|| {
            AcmeError::new(
                "The CA's certificate chain has no certificate for the key of this order (it sent another CA's \
                 certificate or one for another key).",
            )
        })?
        .clone();
    check(&leaf, names, now)?;

    let ordered = leaf_first(&leaf, &received);
    if ordered.len() == 1 && !leaf.is_issued_in_the_name_of(&leaf)
        || ordered.get(1).is_some_and(|next| !leaf.is_issued_in_the_name_of(next))
    {
        let message = format!(
            "the CA's chain does not contain the issuer of the certificate ({}); peers that cannot fetch it will not \
             be able to verify the certificate",
            leaf.issuer()
        );
        log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
    }

    if ordered.iter().zip(&received).any(|(ordered, received)| *ordered != received) {
        let message = "the CA sent its certificate chain in an unusual order; stored leaf first, then its issuers";
        log.write(LogLevel::Warning, LOG_SOURCE, message, None);
    }

    let pem = ordered.iter().map(|certificate| pem_of(certificate.encoded())).collect();
    Ok(IssuedChain { leaf, pem })
}

fn read(pem: &str) -> Result<Vec<Certificate>, AcmeError> {
    let encoded = certificates_in(pem)
        .map_err(|error| AcmeError::new(format!("The CA's certificate chain is damaged or cut off: {error}")))?;
    if encoded.is_empty() {
        return Err(AcmeError::new("The CA sent no certificate (the answer is empty or not PEM)."));
    }

    encoded
        .iter()
        .map(|encoded| Certificate::parse(encoded))
        .collect::<Option<_>>()
        .ok_or_else(|| AcmeError::new("The CA's certificate chain cannot be read: it holds a damaged certificate."))
}

fn check(leaf: &Certificate, names: &[String], now: OffsetDateTime) -> Result<(), AcmeError> {
    let covered = leaf.dns_names();
    if let Some(missing) = names.iter().find(|name| !acme_names::is_covered(covered, name)) {
        return Err(AcmeError::new(format!(
            "The CA issued a certificate that does not cover '{missing}' (it covers {}).",
            covered.join(", ")
        )));
    }

    if leaf.not_after() <= now {
        return Err(AcmeError::new(format!(
            "The CA issued a certificate that is already expired ({}); its clock or this server's is wrong.",
            leaf.not_after()
        )));
    }

    Ok(())
}

fn leaf_first<'a>(leaf: &'a Certificate, received: &'a [Certificate]) -> Vec<&'a Certificate> {
    let mut rest: Vec<_> = received.iter().filter(|certificate| *certificate != leaf).collect();
    let mut ordered = vec![leaf];
    let mut last = leaf;
    while let Some(issuer) = rest.iter().position(|certificate| last.is_issued_in_the_name_of(certificate)) {
        last = rest.remove(issuer);
        ordered.push(last);
    }

    ordered.extend(rest);
    ordered
}
