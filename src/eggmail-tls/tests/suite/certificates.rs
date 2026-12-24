use eggmail_testkit::{CertificateRequest, Random};
use eggmail_tls::Certificate;
use time::macros::datetime;

use crate::pki::{MX, NOW, Pki, certificate_of, self_signed};

#[test]
fn a_certificate_shows_its_names_validity_and_role() {
    let pki = Pki::shared();
    let leaf = certificate_of(&pki.leaf);
    let intermediate = certificate_of(&pki.intermediate);

    assert_eq!(leaf.dns_names(), [MX]);
    assert_eq!(leaf.subject(), "CN=mx.example.com");
    assert_eq!(leaf.issuer(), intermediate.subject());
    assert!(!leaf.is_authority());
    assert!(intermediate.is_authority());
    assert_eq!(leaf.not_before(), datetime!(2020-01-01 0:00 UTC));
    assert_eq!(leaf.not_after(), datetime!(2050-01-01 0:00 UTC));
    assert!(leaf.is_valid_at(NOW));
    assert!(!leaf.is_valid_at(datetime!(2019-12-31 23:59:59 UTC)));
    assert!(!leaf.is_valid_at(datetime!(2050-01-01 0:00:01 UTC)));
}

#[test]
fn a_signature_is_only_valid_for_the_key_that_made_it() {
    let pki = Pki::shared();
    let leaf = certificate_of(&pki.leaf);

    assert!(leaf.is_signed_by(certificate_of(&pki.intermediate).public_key_info()));
    assert!(!leaf.is_signed_by(certificate_of(&pki.root).public_key_info()));
    assert!(!leaf.is_signed_by(certificate_of(&Pki::other().intermediate).public_key_info()));
}

#[test]
fn rsa_signatures_are_checked_too() {
    let root = CertificateRequest::for_authority("RSA Root").with_rsa_key().self_signed();
    let leaf = CertificateRequest::for_hosts(&[MX]).with_rsa_key().signed_by(&root);

    assert!(certificate_of(&leaf).is_signed_by(certificate_of(&root).public_key_info()));
    assert!(!certificate_of(&leaf).is_signed_by(certificate_of(&leaf).public_key_info()));
}

#[test]
fn a_certificate_without_authority_is_not_an_authority_even_with_the_signing_key_usage() {
    let request = CertificateRequest::for_authority("Not A CA").without_authority();

    assert!(!certificate_of(&request.self_signed()).is_authority());
}

#[test]
fn a_wildcard_covers_exactly_one_label() {
    let wildcard = certificate_of(&self_signed(&["*.example.com"]));

    assert!(wildcard.is_for_host("mx.example.com"));
    assert!(wildcard.is_for_host("MX.Example.COM."));
    assert!(!wildcard.is_for_host("example.com"));
    assert!(!wildcard.is_for_host("a.b.example.com"));
    assert!(!wildcard.is_for_host("mx.example.org"));
}

#[test]
fn the_common_name_names_no_host() {
    let leaf = CertificateRequest::for_hosts(&[]).named(MX).self_signed();

    assert!(!certificate_of(&leaf).is_for_host(MX));
}

#[test]
fn damaged_certificates_are_refused_or_read_without_a_panic() {
    let encoded = &Pki::shared().leaf.encoded;
    let mut random = Random::new(1);
    for length in 0..encoded.len() {
        assert_eq!(Certificate::parse(&encoded[..length]), None);
    }

    for _ in 0..4000 {
        let mut damaged = encoded.clone();
        for _ in 0..=random.below(4) {
            let index = random.below(damaged.len());
            damaged[index] = random.byte();
        }

        if let Some(certificate) = Certificate::parse(&damaged) {
            let _ = (certificate.subject(), certificate.issuer(), certificate.is_for_host(MX));
            let _ = certificate.is_signed_by(certificate.public_key_info());
        }
    }
}
