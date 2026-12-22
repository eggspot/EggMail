use std::sync::{Arc, LazyLock};

use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::server::ResolvesServerCert;
use rustls::sign::{CertifiedKey, SingleCertAndKey};
use rustls::{ClientConfig, RootCertStore, SupportedProtocolVersion};

use crate::certificates::{CertificateRequest, IssuedCertificate};

pub struct LocalhostTls {
    pub authority: IssuedCertificate,
    pub certificate: IssuedCertificate,
}

static SHARED: LazyLock<LocalhostTls> = LazyLock::new(|| LocalhostTls::for_host("localhost"));

impl LocalhostTls {
    pub fn shared() -> &'static Self {
        &SHARED
    }

    pub fn for_host(host: &str) -> Self {
        let authority = CertificateRequest::for_authority("Test Authority").self_signed();
        let certificate = CertificateRequest::for_hosts(&[host]).signed_by(&authority);
        Self { authority, certificate }
    }

    pub fn server_certificates(&self) -> Arc<dyn ResolvesServerCert> {
        let chain = vec![CertificateDer::from(self.certificate.encoded.clone())];
        let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(self.certificate.key.clone()));
        let certified = CertifiedKey::from_der(chain, key, &default_provider()).expect("a matching key");
        Arc::new(SingleCertAndKey::from(certified))
    }

    pub fn trusted_roots(&self) -> RootCertStore {
        let mut roots = RootCertStore::empty();
        roots.add(CertificateDer::from(self.authority.encoded.clone())).expect("an authority certificate");
        roots
    }

    pub fn client_config(&self, versions: &[&'static SupportedProtocolVersion]) -> Arc<ClientConfig> {
        let config = ClientConfig::builder_with_provider(Arc::new(default_provider()))
            .with_protocol_versions(versions)
            .expect("supported protocol versions")
            .with_root_certificates(self.trusted_roots())
            .with_no_client_auth();
        Arc::new(config)
    }
}
