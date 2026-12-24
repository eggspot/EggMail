use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eggmail_core::Clock;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::{Resumption, verify_server_cert_signed_by_trust_anchor};
use rustls::crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::server::ParsedCertificate;
use rustls::version::{TLS12, TLS13};
use rustls::{
    CertificateError, ClientConfig, DigitallySignedStruct, Error as RustlsError, RootCertStore, SignatureScheme,
};
use time::OffsetDateTime;

use crate::certificate::Certificate;
use crate::dane;
use crate::failure::TlsFailure;
use crate::policy::{TlsRequirements, Validation};

const MAX_CHAIN_CERTIFICATES: usize = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CertificateProblems {
    pub is_missing: bool,
    pub has_wrong_name: bool,
    pub has_untrusted_chain: bool,
}

impl CertificateProblems {
    pub fn is_none(self) -> bool {
        self == Self::default()
    }
}

impl fmt::Display for CertificateProblems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let names = [
            (self.is_missing, "RemoteCertificateNotAvailable"),
            (self.has_wrong_name, "RemoteCertificateNameMismatch"),
            (self.has_untrusted_chain, "RemoteCertificateChainErrors"),
        ];
        let present: Vec<&str> = names.iter().filter(|(is_present, _)| *is_present).map(|(_, name)| *name).collect();
        f.write_str(if present.is_empty() { "None" } else { "" })?;
        f.write_str(&present.join(", "))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerCertificate {
    pub subject: String,
    pub issuer: String,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerReport {
    pub is_accepted: bool,
    pub is_verified: bool,
    pub failure: Option<TlsFailure>,
    pub problems: CertificateProblems,
    pub certificate: Option<PeerCertificate>,
    pub notes: Vec<String>,
}

#[derive(Clone)]
pub struct TrustStore {
    roots: Arc<RootCertStore>,
    provider: Arc<CryptoProvider>,
}

impl TrustStore {
    pub fn new(roots: RootCertStore) -> Self {
        Self { roots: Arc::new(roots), provider: Arc::new(aws_lc_rs::default_provider()) }
    }

    pub fn trusting<'a>(authorities: impl IntoIterator<Item = &'a [u8]>) -> Self {
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(authorities.into_iter().map(CertificateDer::from));
        Self::new(roots)
    }

    fn check(
        &self,
        encoded: &CertificateDer<'_>,
        leaf: &Certificate,
        intermediates: &[CertificateDer<'_>],
        now: OffsetDateTime,
    ) -> Result<(), TlsFailure> {
        if self
            .roots
            .roots
            .iter()
            .any(|root| leaf.has_subject_and_key(root.subject.as_ref(), root.subject_public_key_info.as_ref()))
        {
            return if leaf.is_valid_at(now) { Ok(()) } else { Err(TlsFailure::CertificateExpired) };
        }

        let seconds = u64::try_from(now.unix_timestamp()).unwrap_or(0);
        ParsedCertificate::try_from(encoded)
            .and_then(|parsed| {
                verify_server_cert_signed_by_trust_anchor(
                    &parsed,
                    &self.roots,
                    &intermediates[..intermediates.len().min(MAX_CHAIN_CERTIFICATES)],
                    UnixTime::since_unix_epoch(Duration::from_secs(seconds)),
                    self.provider.signature_verification_algorithms.all,
                )
            })
            .map_err(|error| chain_failure(&error))
    }
}

fn chain_failure(error: &RustlsError) -> TlsFailure {
    match error {
        RustlsError::InvalidCertificate(
            CertificateError::Expired
            | CertificateError::ExpiredContext { .. }
            | CertificateError::NotValidYet
            | CertificateError::NotValidYetContext { .. },
        ) => TlsFailure::CertificateExpired,
        _ => TlsFailure::CertificateNotTrusted,
    }
}

pub struct PeerVerifier {
    requirements: TlsRequirements,
    trust: TrustStore,
    clock: Arc<dyn Clock>,
    report: Mutex<Option<PeerReport>>,
}

impl fmt::Debug for PeerVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PeerVerifier").field("requirements", &self.requirements).finish_non_exhaustive()
    }
}

impl PeerVerifier {
    pub fn new(requirements: TlsRequirements, trust: TrustStore, clock: Arc<dyn Clock>) -> Arc<Self> {
        Arc::new(Self { requirements, trust, clock, report: Mutex::default() })
    }

    pub fn client_config(self: &Arc<Self>) -> Result<ClientConfig, RustlsError> {
        let mut config = ClientConfig::builder_with_provider(Arc::clone(&self.trust.provider))
            .with_protocol_versions(&[&TLS13, &TLS12])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::clone(self) as Arc<dyn ServerCertVerifier>)
            .with_no_client_auth();
        config.resumption = Resumption::disabled();
        Ok(config)
    }

    pub fn report(&self) -> Option<PeerReport> {
        self.lock().clone()
    }

    pub fn examine(&self, presented: &[CertificateDer<'_>]) -> PeerReport {
        let report = match presented.split_first() {
            None => self.without_certificate(),
            Some((encoded, intermediates)) => match Certificate::parse(encoded) {
                Some(leaf) => self.with_certificate(encoded, &leaf, intermediates),
                None => self.with_unreadable_certificate(),
            },
        };
        *self.lock() = Some(report.clone());
        report
    }

    fn lock(&self) -> MutexGuard<'_, Option<PeerReport>> {
        self.report.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn requires_verification(&self) -> bool {
        matches!(self.requirements.validation, Validation::Pkix { is_enforced: true } | Validation::Dane { .. })
    }

    fn without_certificate(&self) -> PeerReport {
        let is_checked = self.requirements.validation != Validation::Unchecked;
        PeerReport {
            is_accepted: !is_checked,
            is_verified: false,
            failure: is_checked.then_some(TlsFailure::ValidationFailure),
            problems: CertificateProblems { is_missing: true, ..CertificateProblems::default() },
            certificate: None,
            notes: vec!["the server presented no certificate".to_owned()],
        }
    }

    fn with_unreadable_certificate(&self) -> PeerReport {
        let is_checked = self.requirements.validation != Validation::Unchecked;
        PeerReport {
            is_accepted: !self.requires_verification(),
            is_verified: false,
            failure: is_checked.then_some(TlsFailure::ValidationFailure),
            problems: CertificateProblems { has_untrusted_chain: true, ..CertificateProblems::default() },
            certificate: None,
            notes: vec!["the server's certificate cannot be read".to_owned()],
        }
    }

    fn with_certificate(
        &self,
        encoded: &CertificateDer<'_>,
        leaf: &Certificate,
        intermediates: &[CertificateDer<'_>],
    ) -> PeerReport {
        let now = self.clock.now();
        let chain = self.trust.check(encoded, leaf, intermediates, now);
        let has_right_name = leaf.is_for_host(&self.requirements.server_name);
        let problems = CertificateProblems {
            is_missing: false,
            has_wrong_name: !has_right_name,
            has_untrusted_chain: chain.is_err(),
        };
        let mut notes = Vec::new();
        let failure = match &self.requirements.validation {
            Validation::Unchecked => {
                notes.push(format!("certificate not validated by policy; problems found: {problems}"));
                None
            }
            Validation::Pkix { .. } => {
                let name = if has_right_name { Ok(()) } else { Err(TlsFailure::CertificateHostMismatch) };
                chain.and(name).err()
            }
            Validation::Dane { records, reference_names } => {
                let presented: Vec<Certificate> =
                    intermediates.iter().filter_map(|certificate| Certificate::parse(certificate)).collect();
                let verification = dane::verify(records, leaf, &presented, reference_names, now);
                notes.extend(verification.notes);
                verification.result.err()
            }
        };
        let is_verified = match self.requirements.validation {
            Validation::Unchecked => problems.is_none(),
            _ => failure.is_none(),
        };
        let is_accepted = is_verified || !self.requires_verification();
        if let Some(failure) = failure {
            notes.push(format!("validation failed: {failure}"));
            if is_accepted {
                notes.push("validation failure tolerated (policy does not enforce)".to_owned());
            }
        }

        let certificate =
            Some(PeerCertificate { subject: leaf.subject(), issuer: leaf.issuer(), sha256: leaf.sha256() });
        PeerReport { is_accepted, is_verified, failure, problems, certificate, notes }
    }

    fn after_signature_check(
        &self,
        result: Result<HandshakeSignatureValid, RustlsError>,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        if result.is_ok() || self.requires_verification() {
            return result;
        }

        if let Some(report) = self.lock().as_mut() {
            report.is_verified = false;
            report.notes.push("the server did not prove that it holds the certificate's key".to_owned());
            if self.requirements.validation != Validation::Unchecked {
                report.failure.get_or_insert(TlsFailure::ValidationFailure);
            }
        }

        Ok(HandshakeSignatureValid::assertion())
    }
}

impl ServerCertVerifier for PeerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, RustlsError> {
        let presented: Vec<CertificateDer<'_>> = std::iter::once(end_entity)
            .chain(intermediates)
            .map(|encoded| CertificateDer::from(encoded.as_ref()))
            .collect();
        if self.examine(&presented).is_accepted {
            Ok(ServerCertVerified::assertion())
        } else {
            Err(RustlsError::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
        }
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        let algorithms = &self.trust.provider.signature_verification_algorithms;
        self.after_signature_check(verify_tls12_signature(message, certificate, signature, algorithms))
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, RustlsError> {
        let algorithms = &self.trust.provider.signature_verification_algorithms;
        self.after_signature_check(verify_tls13_signature(message, certificate, signature, algorithms))
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.trust.provider.signature_verification_algorithms.supported_schemes()
    }
}
