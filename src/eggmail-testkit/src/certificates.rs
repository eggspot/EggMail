use std::sync::Arc;

use rcgen::{
    BasicConstraints, Certificate, CertificateParams, DnType, ExtendedKeyUsagePurpose, IsCa, Issuer, KeyPair,
    KeyUsagePurpose, PKCS_ECDSA_P256_SHA256, PKCS_RSA_SHA256, RsaKeySize,
};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::ResolvesServerCert;
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use time::OffsetDateTime;
use time::macros::datetime;

const NOT_BEFORE: OffsetDateTime = datetime!(2020-01-01 0:00 UTC);
const NOT_AFTER: OffsetDateTime = datetime!(2050-01-01 0:00 UTC);

pub struct CertificateRequest {
    params: CertificateParams,
    has_rsa_key: bool,
}

pub struct IssuedCertificate {
    pub encoded: Vec<u8>,
    pub key: Vec<u8>,
    issuer: Issuer<'static, KeyPair>,
}

impl IssuedCertificate {
    pub fn for_server(&self) -> Arc<dyn ResolvesServerCert> {
        let chain = vec![CertificateDer::from(self.encoded.clone())];
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.key.clone()));
        let certified = CertifiedKey::from_der(chain, key, &default_provider()).expect("a matching key");
        Arc::new(SingleCertAndKey::from(certified))
    }
}

impl CertificateRequest {
    pub fn for_authority(name: &str) -> Self {
        let mut request = Self::new(name, &[]);
        request.params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        request.params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
        request
    }

    pub fn for_hosts(host_names: &[&str]) -> Self {
        let mut request = Self::new(host_names.first().unwrap_or(&"leaf"), host_names);
        request.params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
        request.params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
        request
    }

    fn new(name: &str, host_names: &[&str]) -> Self {
        let host_names: Vec<String> = host_names.iter().map(|name| (*name).to_owned()).collect();
        let mut params = CertificateParams::new(host_names).expect("host names in ASCII");
        params.distinguished_name.push(DnType::CommonName, name);
        params.not_before = NOT_BEFORE;
        params.not_after = NOT_AFTER;
        params.is_ca = IsCa::ExplicitNoCa;
        Self { params, has_rsa_key: false }
    }

    pub fn named(mut self, name: &str) -> Self {
        self.params.distinguished_name.push(DnType::CommonName, name);
        self
    }

    pub fn with_rsa_key(self) -> Self {
        Self { has_rsa_key: true, ..self }
    }

    pub fn without_authority(mut self) -> Self {
        self.params.is_ca = IsCa::ExplicitNoCa;
        self
    }

    pub fn valid(mut self, not_before: OffsetDateTime, not_after: OffsetDateTime) -> Self {
        self.params.not_before = not_before;
        self.params.not_after = not_after;
        self
    }

    pub fn self_signed(self) -> IssuedCertificate {
        let key = self.new_key();
        let certificate = self.params.self_signed(&key).expect("a certificate");
        self.issued(&certificate, key)
    }

    pub fn signed_by(self, authority: &IssuedCertificate) -> IssuedCertificate {
        let key = self.new_key();
        let certificate = self.params.signed_by(&key, &authority.issuer).expect("a certificate");
        self.issued(&certificate, key)
    }

    fn new_key(&self) -> KeyPair {
        let key = if self.has_rsa_key {
            KeyPair::generate_rsa_for(&PKCS_RSA_SHA256, RsaKeySize::_2048)
        } else {
            KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)
        };
        key.expect("a key pair")
    }

    fn issued(self, certificate: &Certificate, key: KeyPair) -> IssuedCertificate {
        IssuedCertificate {
            encoded: certificate.der().to_vec(),
            key: key.serialize_der(),
            issuer: Issuer::new(self.params, key),
        }
    }
}
