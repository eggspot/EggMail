use std::time::Duration;

use eggmail_core::ids;
use eggmail_core::secrets::{SecretProtector as _, SecretPurpose};
use eggmail_server::tls::material::pem_of;
use eggmail_storage::records::StoredCertificate;
use eggmail_testkit::{CertificateRequest, IssuedCertificate, PlainSecrets};
use eggmail_tls::Certificate;
use p12_keystore::{Certificate as ArchivedCertificate, KeyStore, KeyStoreEntry, PrivateKey, PrivateKeyChain};
use time::OffsetDateTime;

use crate::acme_rig::owned;
use crate::stores::MINUTE;

pub(crate) fn certificate_for(hosts: &[&str], now: OffsetDateTime, lifetime: Duration) -> IssuedCertificate {
    CertificateRequest::for_hosts(hosts).valid(now - 5 * MINUTE, now + lifetime).self_signed()
}

pub(crate) fn stored(name: &str, hosts: &[&str], issued: &IssuedCertificate, now: OffsetDateTime) -> StoredCertificate {
    let leaf = Certificate::parse(&issued.encoded).expect("a certificate");
    StoredCertificate {
        id: ids::new_id(),
        name: name.to_owned(),
        subjects: owned(hosts),
        not_before: leaf.not_before(),
        not_after: leaf.not_after(),
        chain_pem: pem_of(&issued.encoded),
        private_key_protected: PlainSecrets.protect(&issued.key, SecretPurpose::TlsPrivateKey).expect("protected"),
        source: "acme".to_owned(),
        thumbprint: leaf.sha256(),
        active: true,
        version: 0,
        created_at: now,
    }
}

pub(crate) fn archive_of(chain: &[&[u8]], key: &[u8], password: &str) -> Vec<u8> {
    let certificates = chain.iter().map(|one| ArchivedCertificate::from_der(one).expect("a certificate"));
    let key = PrivateKey::from_der(key).expect("a private key");
    let entry = PrivateKeyChain::new("server", key, certificates.collect::<Vec<_>>());
    let mut archive = KeyStore::new();
    archive.add_entry("server", KeyStoreEntry::PrivateKeyChain(entry));
    archive.writer(password).write().expect("an archive")
}

pub(crate) fn key_pem(issued: &IssuedCertificate) -> String {
    pem_of(&issued.key).replace("CERTIFICATE", "PRIVATE KEY")
}
