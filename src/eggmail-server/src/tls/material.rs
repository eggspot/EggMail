use std::path::{Path, PathBuf};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_storage::records::StoredCertificate;
use eggmail_tls::Certificate;
use p12_keystore::{KeyStore, Pkcs12ImportPolicy};
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;
use zeroize::Zeroizing;

use crate::error::{Result, ServerError};
use crate::settings::tls::TlsSettings;

const PEM_LINE_LENGTH: usize = 64;

pub struct CertificateMaterial {
    pub leaf: Certificate,
    pub chain: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateFiles {
    pub certificate: PathBuf,
    pub key: Option<PathBuf>,
    pub password: Option<PathBuf>,
}

impl CertificateFiles {
    pub fn of_settings(settings: &TlsSettings) -> Option<Self> {
        Some(Self {
            certificate: settings.certificate_path.clone()?,
            key: settings.key_path.clone(),
            password: settings.pfx_password_file.clone(),
        })
    }
}

impl CertificateMaterial {
    pub fn new(chain: Vec<CertificateDer<'static>>, key: PrivateKeyDer<'static>) -> Result<Self> {
        let first = chain.first().ok_or_else(|| ServerError::new("The certificate chain is empty."))?;
        let leaf = Certificate::parse(first)
            .ok_or_else(|| ServerError::new("The certificate is not a readable X.509 certificate."))?;
        Ok(Self { leaf, chain, key })
    }

    pub fn of_stored(stored: &StoredCertificate, secrets: &dyn SecretProtector) -> Result<Self> {
        let key = secrets.unprotect(&stored.private_key_protected, SecretPurpose::TlsPrivateKey)?;
        let key = PrivateKeyDer::try_from(key)
            .map_err(|_| ServerError::new("The stored private key is not a readable private key."))?;
        Self::new(certificates_in(&stored.chain_pem)?, key)
    }

    pub fn of_pem(chain: &str, key: &str) -> Result<Self> {
        let key = PrivateKeyDer::from_pem_slice(key.as_bytes()).map_err(|error| {
            ServerError::new("The private key is not an unencrypted PEM private key.").caused_by(error)
        })?;
        Self::new(certificates_in(chain)?, key)
    }

    pub fn of_archive(archive: &[u8], password: &str) -> Result<Self> {
        let store = KeyStore::from_pkcs12(archive, password, Pkcs12ImportPolicy::Relaxed)
            .map_err(|_| ServerError::new("The file is not a PKCS#12 archive that this password opens."))?;
        let (_, entry) =
            store.private_key_chain().ok_or_else(|| ServerError::new("The PKCS#12 archive holds no private key."))?;
        let chain = entry.certs().iter().map(|certificate| certificate.as_der().to_vec().into()).collect();
        Self::new(chain, PrivatePkcs8KeyDer::from(entry.key().as_der().to_vec()).into())
    }

    pub fn of_files(files: &CertificateFiles) -> Result<Self> {
        match &files.key {
            Some(key) => Self::of_pem(&text_of(&files.certificate)?, &text_of(key)?),
            None => {
                let password = files.password.as_deref().map(text_of).transpose()?.unwrap_or_default();
                let archive =
                    std::fs::read(&files.certificate).map_err(|error| unreadable(&files.certificate, error))?;
                Self::of_archive(&archive, password.trim())
            }
        }
    }

    pub fn certified_key(&self) -> Result<CertifiedKey> {
        CertifiedKey::from_der(self.chain.clone(), self.key.clone_key(), &default_provider()).map_err(|error| {
            ServerError::new("The private key does not belong to the certificate, or it cannot be used.")
                .caused_by(error)
        })
    }

    pub fn chain_pem(&self) -> String {
        self.chain.iter().map(|certificate| pem_of(certificate)).collect()
    }
}

fn text_of(path: impl AsRef<Path>) -> Result<Zeroizing<String>> {
    let path = path.as_ref();
    std::fs::read_to_string(path).map(Zeroizing::new).map_err(|error| unreadable(path, error))
}

fn unreadable(path: &Path, error: std::io::Error) -> ServerError {
    ServerError::new(format!("{} cannot be read: {error}", path.display())).caused_by(error)
}

pub fn certificates_in(pem: &str) -> Result<Vec<CertificateDer<'static>>> {
    CertificateDer::pem_slice_iter(pem.as_bytes()).collect::<Result<_, _>>().map_err(|error| {
        ServerError::new(format!("The certificate chain is not complete PEM text: {error}")).caused_by(error)
    })
}

pub fn pem_of(certificate: &[u8]) -> String {
    let encoded = STANDARD.encode(certificate);
    let mut pem = String::from("-----BEGIN CERTIFICATE-----\n");
    let mut rest = encoded.as_str();
    while !rest.is_empty() {
        let (line, remainder) = rest.split_at(rest.len().min(PEM_LINE_LENGTH));
        pem.push_str(line);
        pem.push('\n');
        rest = remainder;
    }

    pem.push_str("-----END CERTIFICATE-----\n");
    pem
}
