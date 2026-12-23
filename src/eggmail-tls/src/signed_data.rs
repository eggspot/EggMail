use aws_lc_rs::digest::{Algorithm, SHA256, SHA384, SHA512, digest};
use rustls::SignatureScheme;
use rustls::sign::CertifiedKey;

use crate::certificate::Certificate;
use crate::der::{INTEGER, OBJECT_IDENTIFIER, OCTET_STRING, SEQUENCE, SET, element};

const EXPLICIT_CONTENT: u8 = 0xA0;
const CERTIFICATES: u8 = 0xA0;
const SIGNED_ATTRIBUTES: u8 = 0xA0;
const VERSION: [u8; 1] = [1];
const NULL: &[u8] = &[0x05, 0x00];

const OID_DATA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x01];
const OID_SIGNED_DATA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02];
const OID_CONTENT_TYPE: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x03];
const OID_MESSAGE_DIGEST: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x04];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_SHA384: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02];
const OID_SHA512: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03];
const OID_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x01];
const OID_ECDSA_WITH_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02];
const OID_ECDSA_WITH_SHA384: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x03];
const OID_ECDSA_WITH_SHA512: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x04];

const SCHEMES: [SignatureScheme; 4] = [
    SignatureScheme::ECDSA_NISTP256_SHA256,
    SignatureScheme::ECDSA_NISTP384_SHA384,
    SignatureScheme::ECDSA_NISTP521_SHA512,
    SignatureScheme::RSA_PKCS1_SHA256,
];

struct Algorithms {
    digest: &'static Algorithm,
    digest_identifier: Vec<u8>,
    signature_identifier: Vec<u8>,
}

impl Algorithms {
    fn of(scheme: SignatureScheme) -> Option<Self> {
        let (digest, digest_oid, signature_oid, parameters): (_, _, _, &[u8]) = match scheme {
            SignatureScheme::ECDSA_NISTP256_SHA256 => (&SHA256, OID_SHA256, OID_ECDSA_WITH_SHA256, &[]),
            SignatureScheme::ECDSA_NISTP384_SHA384 => (&SHA384, OID_SHA384, OID_ECDSA_WITH_SHA384, &[]),
            SignatureScheme::ECDSA_NISTP521_SHA512 => (&SHA512, OID_SHA512, OID_ECDSA_WITH_SHA512, &[]),
            SignatureScheme::RSA_PKCS1_SHA256 => (&SHA256, OID_SHA256, OID_RSA, NULL),
            _ => return None,
        };
        Some(Self {
            digest,
            digest_identifier: element(SEQUENCE, &[&identifier(digest_oid)]),
            signature_identifier: element(SEQUENCE, &[&identifier(signature_oid), parameters]),
        })
    }
}

pub fn signed_data(content: &[u8], key: &CertifiedKey) -> Option<Vec<u8>> {
    let signer = key.key.choose_scheme(&SCHEMES)?;
    let algorithms = Algorithms::of(signer.scheme())?;
    let signer_certificate = Certificate::parse(key.cert.first()?)?;
    let attributes = [
        attribute(OID_CONTENT_TYPE, &identifier(OID_DATA)),
        attribute(OID_MESSAGE_DIGEST, &element(OCTET_STRING, &[digest(algorithms.digest, content).as_ref()])),
    ]
    .concat();
    let signature = signer.sign(&element(SET, &[&attributes])).ok()?;

    let version = element(INTEGER, &[&VERSION]);
    let signer_info = element(
        SEQUENCE,
        &[
            &version,
            &signer_certificate.issuer_and_serial_number(),
            &algorithms.digest_identifier,
            &element(SIGNED_ATTRIBUTES, &[&attributes]),
            &algorithms.signature_identifier,
            &element(OCTET_STRING, &[&signature]),
        ],
    );
    let wrapped = element(EXPLICIT_CONTENT, &[&element(OCTET_STRING, &[content])]);
    let certificates: Vec<&[u8]> = key.cert.iter().map(AsRef::as_ref).collect();
    let signed = element(
        SEQUENCE,
        &[
            &version,
            &element(SET, &[&algorithms.digest_identifier]),
            &element(SEQUENCE, &[&identifier(OID_DATA), &wrapped]),
            &element(CERTIFICATES, &certificates),
            &element(SET, &[&signer_info]),
        ],
    );
    Some(element(SEQUENCE, &[&identifier(OID_SIGNED_DATA), &element(EXPLICIT_CONTENT, &[&signed])]))
}

fn identifier(oid: &[u8]) -> Vec<u8> {
    element(OBJECT_IDENTIFIER, &[oid])
}

fn attribute(oid: &[u8], value: &[u8]) -> Vec<u8> {
    element(SEQUENCE, &[&identifier(oid), &element(SET, &[value])])
}
