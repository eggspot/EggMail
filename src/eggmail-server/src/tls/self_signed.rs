use std::time::Duration;

use eggmail_core::ids;
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_storage::records::StoredCertificate;
use eggmail_tls::Certificate;
use rcgen::{
    CertificateParams, DistinguishedName, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose,
    PKCS_ECDSA_P256_SHA256,
};
use time::OffsetDateTime;
use zeroize::Zeroizing;

use super::material::pem_of;
use crate::error::{Result, ServerError};

pub const SOURCE: &str = "selfsigned";

const LOCAL_NAME: &str = "localhost";
const CLOCK_DIFFERENCE: Duration = Duration::from_mins(5);
const LIFETIME: Duration = Duration::from_hours(365 * 24);
const SHOWN_THUMBPRINT_LENGTH: usize = 8;

pub fn create(host_name: &str, secrets: &dyn SecretProtector, now: OffsetDateTime) -> Result<StoredCertificate> {
    let host_name = host_name.to_ascii_lowercase();
    let mut subjects = vec![host_name.clone()];
    if host_name != LOCAL_NAME {
        subjects.push(LOCAL_NAME.to_owned());
    }

    let (encoded, key) = issue(&host_name, subjects.clone(), now).map_err(|error| {
        ServerError::new(format!("A self-signed certificate for '{host_name}' cannot be created: {error}"))
            .caused_by(error)
    })?;
    let certificate = Certificate::parse(&encoded)
        .ok_or_else(|| ServerError::new("The new self-signed certificate cannot be read back."))?;
    let thumbprint = certificate.sha256();
    Ok(StoredCertificate {
        id: ids::new_id_at(now),
        name: format!("{SOURCE}:{host_name}:{}", &thumbprint[..SHOWN_THUMBPRINT_LENGTH]),
        subjects,
        not_before: certificate.not_before(),
        not_after: certificate.not_after(),
        chain_pem: pem_of(&encoded),
        private_key_protected: secrets.protect(&key, SecretPurpose::TlsPrivateKey)?,
        source: SOURCE.to_owned(),
        thumbprint,
        active: true,
        version: 0,
        created_at: now,
    })
}

fn issue(
    host_name: &str,
    subjects: Vec<String>,
    now: OffsetDateTime,
) -> Result<(Vec<u8>, Zeroizing<Vec<u8>>), rcgen::Error> {
    let mut params = CertificateParams::new(subjects)?;
    params.distinguished_name = DistinguishedName::new();
    params.distinguished_name.push(DnType::CommonName, host_name);
    params.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    params.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    params.not_before = now - CLOCK_DIFFERENCE;
    params.not_after = now + LIFETIME;
    let key = KeyPair::generate_for(&PKCS_ECDSA_P256_SHA256)?;
    let certificate = params.self_signed(&key)?;
    Ok((certificate.der().to_vec(), Zeroizing::new(key.serialize_der())))
}
