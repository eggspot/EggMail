use std::sync::LazyLock;

use aws_lc_rs::digest::{SHA256, SHA512, digest};
use eggmail_dns::TlsaRecord;
use eggmail_testkit::{CertificateRequest, IssuedCertificate};
use eggmail_tls::Certificate;
use time::OffsetDateTime;
use time::macros::datetime;

pub(crate) const MX: &str = "mx.example.com";
pub(crate) const NOW: OffsetDateTime = datetime!(2026-10-12 12:00 UTC);

pub(crate) struct Pki {
    pub(crate) root: IssuedCertificate,
    pub(crate) intermediate: IssuedCertificate,
    pub(crate) leaf: IssuedCertificate,
}

static SHARED: LazyLock<Pki> = LazyLock::new(|| Pki::for_hosts(&[MX]));
static OTHER: LazyLock<Pki> = LazyLock::new(|| Pki::for_hosts(&[MX]));

impl Pki {
    pub(crate) fn shared() -> &'static Self {
        &SHARED
    }

    pub(crate) fn other() -> &'static Self {
        &OTHER
    }

    pub(crate) fn for_hosts(host_names: &[&str]) -> Self {
        Self::with_leaf(CertificateRequest::for_hosts(host_names))
    }

    pub(crate) fn with_leaf(leaf: CertificateRequest) -> Self {
        let root = CertificateRequest::for_authority("Test Root").self_signed();
        let intermediate = CertificateRequest::for_authority("Test Intermediate").signed_by(&root);
        let leaf = leaf.signed_by(&intermediate);
        Self { root, intermediate, leaf }
    }

    pub(crate) fn full_chain(&self) -> Vec<Certificate> {
        parsed(&[&self.leaf, &self.intermediate, &self.root])
    }

    pub(crate) fn chain_without_root(&self) -> Vec<Certificate> {
        parsed(&[&self.leaf, &self.intermediate])
    }
}

pub(crate) fn parsed(certificates: &[&IssuedCertificate]) -> Vec<Certificate> {
    certificates.iter().map(|certificate| certificate_of(certificate)).collect()
}

pub(crate) fn certificate_of(issued: &IssuedCertificate) -> Certificate {
    Certificate::parse(&issued.encoded).expect("a certificate")
}

pub(crate) fn self_signed(host_names: &[&str]) -> IssuedCertificate {
    CertificateRequest::for_hosts(host_names).self_signed()
}

pub(crate) fn expired_yesterday(host_names: &[&str]) -> CertificateRequest {
    CertificateRequest::for_hosts(host_names).valid(datetime!(2026-09-12 12:00 UTC), datetime!(2026-10-11 12:00 UTC))
}

pub(crate) fn tlsa(certificate: &IssuedCertificate, usage: u8, selector: u8, matching_type: u8) -> TlsaRecord {
    let certificate = certificate_of(certificate);
    let selected = if selector == 0 { certificate.encoded() } else { certificate.public_key_info() };
    let data = match matching_type {
        0 => selected.to_vec(),
        1 => digest(&SHA256, selected).as_ref().to_vec(),
        2 => digest(&SHA512, selected).as_ref().to_vec(),
        other => panic!("matching type {other} has no data"),
    };
    TlsaRecord { usage, selector, matching_type, data }
}
