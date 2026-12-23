use eggmail_core::secrets::{SecretProtector as _, SecretPurpose};
use eggmail_server::tls::acme_names::{is_covered, matches, normalize, normalize_all};
use eggmail_server::tls::material::{CertificateMaterial, pem_of};
use eggmail_server::tls::self_signed;
use eggmail_testkit::{CertificateRequest, PlainSecrets};

use crate::acme_rig::owned;
use crate::certificate_samples::{archive_of, certificate_for, key_pem, stored};
use crate::stores::{DAY, START};

const HOST: &str = "mx.example.com";

#[test]
fn a_self_signed_certificate_survives_protected_storage() {
    let created = self_signed::create("MX.example.com", &PlainSecrets, START).expect("created");
    assert_eq!((created.source.as_str(), created.active), (self_signed::SOURCE, true));
    assert_eq!(created.subjects, owned(&[HOST, "localhost"]));
    assert_eq!(created.name, format!("selfsigned:{HOST}:{}", &created.thumbprint[..8]));
    assert!(created.not_before < START && created.not_after == START + 365 * DAY);
    assert!(!created.chain_pem.contains("PRIVATE KEY"));

    let material = CertificateMaterial::of_stored(&created, &PlainSecrets).expect("usable");
    assert_eq!((material.chain.len(), material.leaf.sha256()), (1, created.thumbprint.clone()));
    assert!(material.leaf.is_for_host(HOST) && material.leaf.is_for_host("localhost"));
    material.certified_key().expect("the key belongs to the certificate");
    assert!(PlainSecrets.unprotect(&created.private_key_protected, SecretPurpose::DkimKey).is_err());

    let local = self_signed::create("localhost", &PlainSecrets, START).expect("created");
    assert_eq!(local.subjects, owned(&["localhost"]));
}

#[test]
fn pem_files_and_archives_give_the_same_certificate_and_key() {
    let authority = CertificateRequest::for_authority("Test CA").self_signed();
    let leaf = CertificateRequest::for_hosts(&[HOST]).signed_by(&authority);
    let chain = pem_of(&leaf.encoded) + &pem_of(&authority.encoded);
    let archive = archive_of(&[&leaf.encoded, &authority.encoded], &leaf.key, "secret");
    for material in [
        CertificateMaterial::of_pem(&chain, &key_pem(&leaf)).expect("usable PEM"),
        CertificateMaterial::of_archive(&archive, "secret").expect("a usable archive"),
    ] {
        assert!(material.leaf.is_for_host(HOST));
        assert_eq!(material.chain_pem(), chain);
        material.certified_key().expect("the key belongs to the certificate");
    }

    let error = CertificateMaterial::of_archive(&archive, "wrong").err().expect("refused");
    assert_eq!(error.to_string(), "The file is not a PKCS#12 archive that this password opens.");
}

#[test]
fn unusable_material_is_refused_with_a_reason() {
    let (one, other) = (certificate_for(&[HOST], START, DAY), certificate_for(&[HOST], START, DAY));
    let chain = pem_of(&one.encoded);
    for (chain, key, expected) in [
        (chain.as_str(), "not a key", "not an unencrypted PEM private key"),
        ("", key_pem(&one).as_str(), "The certificate chain is empty"),
        ("not a certificate", &key_pem(&one), "The certificate chain is empty"),
        (&chain[..chain.len() / 2], &key_pem(&one), "The certificate chain is not complete PEM text"),
        (&pem_of(b"not a certificate"), &key_pem(&one), "not a readable X.509 certificate"),
    ] {
        let error = CertificateMaterial::of_pem(chain, key).err().expect("refused").to_string();
        assert!(error.contains(expected), "{expected}: {error}");
    }

    let mismatched = CertificateMaterial::of_pem(&chain, &key_pem(&other)).expect("readable");
    let error = mismatched.certified_key().err().expect("refused").to_string();
    assert!(error.contains("does not belong to the certificate"), "{error}");
}

#[test]
fn a_stored_key_for_another_purpose_or_certificate_is_refused() {
    let (one, other) = (certificate_for(&[HOST], START, DAY), certificate_for(&[HOST], START, DAY));
    let mut record = stored("default", &[HOST], &one, START);
    record.private_key_protected = PlainSecrets.protect(&one.key, SecretPurpose::DkimKey).expect("protected");
    assert!(CertificateMaterial::of_stored(&record, &PlainSecrets).is_err());
    record.private_key_protected = PlainSecrets.protect(&other.key, SecretPurpose::TlsPrivateKey).expect("protected");
    assert!(CertificateMaterial::of_stored(&record, &PlainSecrets).expect("readable").certified_key().is_err());
}

#[test]
fn a_certificate_name_matches_its_host_and_a_wildcard_one_label() {
    for (name, host, expected) in [
        ("example.com", "example.com", true),
        ("EXAMPLE.com", "example.COM.", true),
        ("*.example.com", "mx.example.com", true),
        ("*.example.com", "a.b.example.com", false),
        ("*.example.com", "example.com", false),
        ("*.example.com", ".example.com", false),
        ("mx.example.com", "example.com", false),
    ] {
        assert_eq!(matches(name, host), expected, "{name} {host}");
    }
}

#[test]
fn an_ordered_wildcard_is_covered_by_that_wildcard_only() {
    let names = owned(&["*.example.com", "example.org"]);
    for (ordered, expected) in [
        ("*.example.com", true),
        ("MX.example.com", true),
        ("example.com", false),
        ("example.org", true),
        ("*.example.org", false),
    ] {
        assert_eq!(is_covered(&names, ordered), expected, "{ordered}");
    }
}

#[test]
fn only_public_host_names_can_be_ordered() {
    for (name, expected) in [
        ("Mail.Bücher.Example.", "mail.xn--bcher-kva.example"),
        (" mx.example.com ", "mx.example.com"),
        ("*.Example.com", "*.example.com"),
    ] {
        assert_eq!(normalize(name).as_deref(), Ok(expected), "{name}");
    }

    for name in [
        "localhost",
        "192.0.2.10",
        "2001:db8::1",
        "mail_server.example",
        "a*.example.com",
        "*.*.example.com",
        "*.com",
        "*",
        "",
    ] {
        assert!(normalize(name).is_err(), "{name}");
    }

    let names = owned(&["b.example.com", "B.example.com.", "a.example.com"]);
    assert_eq!(normalize_all(&names), Ok(owned(&["b.example.com", "a.example.com"])));
}
