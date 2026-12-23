use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_ASN1, RSA_PKCS1_2048_8192_SHA256, UnparsedPublicKey, VerificationAlgorithm,
};
use eggmail_testkit::{CertificateRequest, IssuedCertificate};
use eggmail_tls::signed_data;
use rustls::crypto::aws_lc_rs::default_provider;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;

use crate::pki::{MX, certificate_of};

const CONTENT: &[u8] = b"<plist version=\"1.0\"/>";
const ATTRIBUTES_WITHOUT_DIGEST: &[u8] = &[
    0x30, 0x18, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x03, 0x31, 0x0B, 0x06, 0x09, 0x2A, 0x86,
    0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01, 0x30, 0x2F, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09,
    0x04, 0x31, 0x22, 0x04, 0x20,
];
const LENGTH_OF_ATTRIBUTES: u8 = 0x4B;
const ECDSA_WITH_SHA256: &[u8] = &[0x30, 0x0A, 0x06, 0x08, 0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02];
const RSA: &[u8] = &[0x30, 0x0D, 0x06, 0x09, 0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01, 0x05, 0x00];

fn key_of(chain: &[&IssuedCertificate]) -> CertifiedKey {
    let certificates = chain.iter().map(|certificate| CertificateDer::from(certificate.encoded.clone())).collect();
    let key = PrivateKeyDer::from(PrivatePkcs8KeyDer::from(chain[0].key.clone()));
    CertifiedKey::from_der(certificates, key, &default_provider()).expect("a matching key")
}

fn after<'d>(data: &'d [u8], part: &[u8]) -> &'d [u8] {
    let position = data.windows(part.len()).position(|window| window == part);
    &data[position.expect("the part is in the data") + part.len()..]
}

fn content_of_octets(data: &[u8]) -> &[u8] {
    match data {
        [0x04, 0x82, high, low, content @ ..] => {
            assert_eq!(content.len(), usize::from(*high) << 8 | usize::from(*low));
            content
        }
        [0x04, 0x81, length, content @ ..] | [0x04, length, content @ ..] => {
            assert_eq!(content.len(), usize::from(*length));
            content
        }
        _ => panic!("no octets at {data:02X?}"),
    }
}

#[test]
fn the_signature_covers_the_content_and_is_made_with_the_key_of_the_certificate() {
    let authority = CertificateRequest::for_authority("Signing Authority").self_signed();
    let request = || CertificateRequest::for_hosts(&[MX]);
    let cases: [(IssuedCertificate, &[u8], &'static dyn VerificationAlgorithm); 2] = [
        (request().signed_by(&authority), ECDSA_WITH_SHA256, &ECDSA_P256_SHA256_ASN1),
        (request().with_rsa_key().signed_by(&authority), RSA, &RSA_PKCS1_2048_8192_SHA256),
    ];
    for (leaf, algorithm_identifier, algorithm) in cases {
        let signed = signed_data(CONTENT, &key_of(&[&leaf, &authority])).expect("the key can sign");
        for part in [CONTENT, &leaf.encoded, &authority.encoded] {
            after(&signed, part);
        }

        let attributes = [ATTRIBUTES_WITHOUT_DIGEST, digest(&SHA256, CONTENT).as_ref()].concat();
        let after_attributes = after(&signed, &[&[0xA0, LENGTH_OF_ATTRIBUTES][..], &attributes].concat());
        let signature = after_attributes.strip_prefix(algorithm_identifier).expect("the algorithm of the signature");
        let signed_attributes = [&[0x31, LENGTH_OF_ATTRIBUTES][..], &attributes].concat();
        UnparsedPublicKey::new(algorithm, certificate_of(&leaf).public_key_info())
            .verify(&signed_attributes, content_of_octets(signature))
            .expect("the signature is valid");
    }
}
