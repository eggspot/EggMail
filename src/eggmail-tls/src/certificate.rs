use std::fmt::Write as _;

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::signature::{
    ECDSA_P256_SHA256_ASN1, ECDSA_P256_SHA384_ASN1, ECDSA_P256_SHA512_ASN1, ECDSA_P384_SHA256_ASN1,
    ECDSA_P384_SHA384_ASN1, ECDSA_P384_SHA512_ASN1, ECDSA_P521_SHA256_ASN1, ECDSA_P521_SHA384_ASN1,
    ECDSA_P521_SHA512_ASN1, RSA_PKCS1_2048_8192_SHA256, RSA_PKCS1_2048_8192_SHA384, RSA_PKCS1_2048_8192_SHA512,
    UnparsedPublicKey, VerificationAlgorithm,
};
use eggmail_core::{hex, host_names};
use time::{Date, Month, OffsetDateTime, PrimitiveDateTime, Time};

use crate::der::{self, Element, Reader};

const VERSION: u8 = 0xA0;
const ISSUER_ID: u8 = 0x81;
const SUBJECT_ID: u8 = 0x82;
const EXTENSIONS: u8 = 0xA3;
const DNS_NAME: u8 = 0x82;

const OID_SUBJECT_ALT_NAME: &[u8] = &[0x55, 0x1D, 0x11];
const OID_BASIC_CONSTRAINTS: &[u8] = &[0x55, 0x1D, 0x13];
const OID_KEY_USAGE: &[u8] = &[0x55, 0x1D, 0x0F];
const KEY_CERT_SIGN: u8 = 0x04;

const OID_SHA256_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0B];
const OID_SHA384_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0C];
const OID_SHA512_WITH_RSA: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x01, 0x0D];
const OID_ECDSA_WITH_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02];
const OID_ECDSA_WITH_SHA384: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x03];
const OID_ECDSA_WITH_SHA512: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x04];
const OID_P256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];
const OID_P384: &[u8] = &[0x2B, 0x81, 0x04, 0x00, 0x22];
const OID_P521: &[u8] = &[0x2B, 0x81, 0x04, 0x00, 0x23];

const MAX_DNS_NAMES: usize = 256;
const MAX_DISPLAY_LENGTH: usize = 512;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Certificate {
    encoded: Vec<u8>,
    signed_part: Vec<u8>,
    signature_algorithm: Vec<u8>,
    signature: Vec<u8>,
    serial_number: Vec<u8>,
    issuer: Vec<u8>,
    subject: Vec<u8>,
    public_key_info: Vec<u8>,
    not_before: OffsetDateTime,
    not_after: OffsetDateTime,
    dns_names: Vec<String>,
    is_authority: bool,
}

impl Certificate {
    pub fn parse(encoded: &[u8]) -> Option<Self> {
        let mut outer = Reader::new(encoded).expect(der::SEQUENCE)?.children();
        let signed_part = outer.expect(der::SEQUENCE)?;
        let signature_algorithm = outer.expect(der::SEQUENCE)?.children().expect(der::OBJECT_IDENTIFIER)?;
        let signature = whole_bytes(&outer.expect(der::BIT_STRING)?)?;

        let mut fields = signed_part.children();
        let has_version = fields.read_if(VERSION).is_some();
        let serial_number = fields.expect(der::INTEGER)?;
        fields.expect(der::SEQUENCE)?;
        let issuer = fields.expect(der::SEQUENCE)?;
        let mut validity = fields.expect(der::SEQUENCE)?.children();
        let (not_before, not_after) = (time(&validity.read()?)?, time(&validity.read()?)?);
        let subject = fields.expect(der::SEQUENCE)?;
        let public_key_info = fields.expect(der::SEQUENCE)?;
        fields.read_if(ISSUER_ID);
        fields.read_if(SUBJECT_ID);
        let extensions = match fields.read_if(EXTENSIONS) {
            Some(extensions) => Extensions::read(extensions.children().expect(der::SEQUENCE)?.children()),
            None => Extensions::default(),
        };
        Some(Self {
            encoded: encoded.to_vec(),
            signed_part: signed_part.encoded.to_vec(),
            signature_algorithm: signature_algorithm.content.to_vec(),
            signature: signature.to_vec(),
            serial_number: serial_number.encoded.to_vec(),
            issuer: issuer.encoded.to_vec(),
            subject: subject.encoded.to_vec(),
            public_key_info: public_key_info.encoded.to_vec(),
            not_before,
            not_after,
            is_authority: extensions.may_sign_certificates.unwrap_or(true)
                && extensions.is_authority.unwrap_or(!has_version),
            dns_names: extensions.dns_names,
        })
    }

    pub fn encoded(&self) -> &[u8] {
        &self.encoded
    }

    pub fn public_key_info(&self) -> &[u8] {
        &self.public_key_info
    }

    pub fn dns_names(&self) -> &[String] {
        &self.dns_names
    }

    pub fn is_authority(&self) -> bool {
        self.is_authority
    }

    pub fn not_before(&self) -> OffsetDateTime {
        self.not_before
    }

    pub fn not_after(&self) -> OffsetDateTime {
        self.not_after
    }

    pub fn is_valid_at(&self, time: OffsetDateTime) -> bool {
        (self.not_before..=self.not_after).contains(&time)
    }

    pub fn subject(&self) -> String {
        display_name(&self.subject)
    }

    pub fn issuer(&self) -> String {
        display_name(&self.issuer)
    }

    pub fn sha256(&self) -> String {
        hex::encode(digest(&SHA256, &self.encoded).as_ref())
    }

    pub fn is_for_host(&self, host: &str) -> bool {
        host_names::normalize(host)
            .is_some_and(|host| self.dns_names.iter().any(|name| covers(name.trim_end_matches('.'), &host)))
    }

    pub fn is_issued_in_the_name_of(&self, authority: &Self) -> bool {
        self.issuer == authority.subject
    }

    pub fn is_signed_by(&self, public_key_info: &[u8]) -> bool {
        let algorithm = signature_algorithm(&self.signature_algorithm, public_key_info);
        algorithm.is_some_and(|algorithm| {
            UnparsedPublicKey::new(algorithm, public_key_info).verify(&self.signed_part, &self.signature).is_ok()
        })
    }

    pub(crate) fn issuer_and_serial_number(&self) -> Vec<u8> {
        der::element(der::SEQUENCE, &[&self.issuer, &self.serial_number])
    }

    pub(crate) fn has_subject_and_key(&self, subject: &[u8], public_key_info: &[u8]) -> bool {
        content_of(&self.subject) == Some(subject) && content_of(&self.public_key_info) == Some(public_key_info)
    }
}

#[derive(Default)]
struct Extensions {
    dns_names: Vec<String>,
    is_authority: Option<bool>,
    may_sign_certificates: Option<bool>,
}

impl Extensions {
    fn read(mut list: Reader<'_>) -> Self {
        let mut extensions = Self::default();
        while let Some(extension) = list.expect(der::SEQUENCE) {
            extensions.apply(extension.children());
        }

        extensions
    }

    fn apply(&mut self, mut extension: Reader<'_>) -> Option<()> {
        let identifier = extension.expect(der::OBJECT_IDENTIFIER)?;
        extension.read_if(der::BOOLEAN);
        let mut value = Reader::new(extension.expect(der::OCTET_STRING)?.content);
        match identifier.content {
            OID_SUBJECT_ALT_NAME => self.add_dns_names(value.expect(der::SEQUENCE)?.children()),
            OID_BASIC_CONSTRAINTS => {
                let is_authority = value.expect(der::SEQUENCE)?.children().read_if(der::BOOLEAN);
                self.is_authority = Some(is_authority.is_some_and(|flag| flag.content != [0]));
            }
            OID_KEY_USAGE => {
                let usages = value.expect(der::BIT_STRING)?.content.get(1).copied().unwrap_or(0);
                self.may_sign_certificates = Some(usages & KEY_CERT_SIGN != 0);
            }
            _ => {}
        }

        Some(())
    }

    fn add_dns_names(&mut self, mut names: Reader<'_>) {
        while let Some(name) = names.read()
            && self.dns_names.len() < MAX_DNS_NAMES
        {
            if name.tag == DNS_NAME && name.content.is_ascii() {
                self.dns_names.push(String::from_utf8_lossy(name.content).to_ascii_lowercase());
            }
        }
    }
}

fn whole_bytes<'a>(bits: &Element<'a>) -> Option<&'a [u8]> {
    bits.content.split_first().filter(|(unused_bits, _)| **unused_bits == 0).map(|(_, bytes)| bytes)
}

fn content_of(encoded: &[u8]) -> Option<&[u8]> {
    Reader::new(encoded).read().map(|element| element.content)
}

fn time(element: &Element<'_>) -> Option<OffsetDateTime> {
    let digits = std::str::from_utf8(element.content).ok()?.strip_suffix('Z')?;
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }

    let (year, rest) = match (element.tag, digits.len()) {
        (der::UTC_TIME, 12) => {
            let year = digits[..2].parse::<i32>().ok()?;
            (if year < 50 { 2000 + year } else { 1900 + year }, &digits[2..])
        }
        (der::GENERALIZED_TIME, 14) => (digits[..4].parse().ok()?, &digits[4..]),
        _ => return None,
    };
    let part = |index: usize| rest[2 * index..2 * index + 2].parse::<u8>().ok();
    let date = Date::from_calendar_date(year, Month::try_from(part(0)?).ok()?, part(1)?).ok()?;
    let time = Time::from_hms(part(2)?, part(3)?, part(4)?).ok()?;
    Some(PrimitiveDateTime::new(date, time).assume_utc())
}

fn covers(name: &str, host: &str) -> bool {
    let Some(parent) = name.strip_prefix("*.") else {
        return name == host;
    };
    let is_usable = parent.contains('.') && !parent.contains('*');
    is_usable && host.split_once('.').is_some_and(|(label, rest)| !label.is_empty() && rest == parent)
}

fn signature_algorithm(identifier: &[u8], public_key_info: &[u8]) -> Option<&'static dyn VerificationAlgorithm> {
    let rsa: &'static dyn VerificationAlgorithm = match identifier {
        OID_SHA256_WITH_RSA => &RSA_PKCS1_2048_8192_SHA256,
        OID_SHA384_WITH_RSA => &RSA_PKCS1_2048_8192_SHA384,
        OID_SHA512_WITH_RSA => &RSA_PKCS1_2048_8192_SHA512,
        _ => return ecdsa_algorithm(identifier, curve(public_key_info)?),
    };
    Some(rsa)
}

fn ecdsa_algorithm(identifier: &[u8], curve: &[u8]) -> Option<&'static dyn VerificationAlgorithm> {
    Some(match (curve, identifier) {
        (OID_P256, OID_ECDSA_WITH_SHA256) => &ECDSA_P256_SHA256_ASN1,
        (OID_P256, OID_ECDSA_WITH_SHA384) => &ECDSA_P256_SHA384_ASN1,
        (OID_P256, OID_ECDSA_WITH_SHA512) => &ECDSA_P256_SHA512_ASN1,
        (OID_P384, OID_ECDSA_WITH_SHA256) => &ECDSA_P384_SHA256_ASN1,
        (OID_P384, OID_ECDSA_WITH_SHA384) => &ECDSA_P384_SHA384_ASN1,
        (OID_P384, OID_ECDSA_WITH_SHA512) => &ECDSA_P384_SHA512_ASN1,
        (OID_P521, OID_ECDSA_WITH_SHA256) => &ECDSA_P521_SHA256_ASN1,
        (OID_P521, OID_ECDSA_WITH_SHA384) => &ECDSA_P521_SHA384_ASN1,
        (OID_P521, OID_ECDSA_WITH_SHA512) => &ECDSA_P521_SHA512_ASN1,
        _ => return None,
    })
}

fn curve(public_key_info: &[u8]) -> Option<&[u8]> {
    let mut algorithm =
        Reader::new(public_key_info).expect(der::SEQUENCE)?.children().expect(der::SEQUENCE)?.children();
    algorithm.expect(der::OBJECT_IDENTIFIER)?;
    Some(algorithm.expect(der::OBJECT_IDENTIFIER)?.content)
}

fn display_name(encoded: &[u8]) -> String {
    let mut parts = Vec::new();
    let mut names = Reader::new(content_of(encoded).unwrap_or_default());
    while let Some(set) = names.expect(der::SET) {
        let mut attributes = Vec::new();
        let mut members = set.children();
        while let Some(attribute) =
            members.expect(der::SEQUENCE).and_then(|member| display_attribute(member.children()))
        {
            attributes.push(attribute);
        }

        parts.push(attributes.join(" + "));
    }

    parts.reverse();
    let name = parts.join(", ");
    name.char_indices().nth(MAX_DISPLAY_LENGTH).map_or(name.as_str(), |(end, _)| &name[..end]).to_owned()
}

fn display_attribute(mut attribute: Reader<'_>) -> Option<String> {
    let label = attribute_label(attribute.expect(der::OBJECT_IDENTIFIER)?.content);
    let value = attribute_text(&attribute.read()?);
    let needs_quotes = value.contains([',', '+', '=', '"', '\n', '<', '>', '#', ';']) || value.trim() != value;
    Some(if needs_quotes { format!("{label}=\"{}\"", value.replace('"', "\"\"")) } else { format!("{label}={value}") })
}

fn attribute_label(identifier: &[u8]) -> String {
    let known = match identifier {
        [0x55, 0x04, 0x03] => "CN",
        [0x55, 0x04, 0x05] => "SERIALNUMBER",
        [0x55, 0x04, 0x06] => "C",
        [0x55, 0x04, 0x07] => "L",
        [0x55, 0x04, 0x08] => "ST",
        [0x55, 0x04, 0x09] => "STREET",
        [0x55, 0x04, 0x0A] => "O",
        [0x55, 0x04, 0x0B] => "OU",
        [0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x09, 0x01] => "E",
        [0x09, 0x92, 0x26, 0x89, 0x93, 0xF2, 0x2C, 0x64, 0x01, 0x19] => "DC",
        _ => return dotted(identifier),
    };
    known.to_owned()
}

fn dotted(identifier: &[u8]) -> String {
    let mut numbers = Vec::new();
    let mut number = 0_u64;
    for byte in identifier {
        number = (number << 7) | u64::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            numbers.push(number);
            number = 0;
        }
    }

    let Some((first, rest)) = numbers.split_first() else {
        return String::new();
    };
    let root = (first / 40).min(2);
    let mut text = format!("{root}.{}", first - 40 * root);
    for number in rest {
        let _ = write!(text, ".{number}");
    }

    text
}

fn attribute_text(value: &Element<'_>) -> String {
    const LATIN1_STRING: u8 = 0x14;
    const UTF16_STRING: u8 = 0x1E;
    match value.tag {
        LATIN1_STRING => value.content.iter().copied().map(char::from).collect(),
        UTF16_STRING => {
            let units: Vec<u16> =
                value.content.as_chunks::<2>().0.iter().map(|pair| u16::from_be_bytes([pair[0], pair[1]])).collect();
            String::from_utf16_lossy(&units)
        }
        _ => String::from_utf8_lossy(value.content).into_owned(),
    }
}
