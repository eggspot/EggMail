mod lookup;
mod verification;

use aws_lc_rs::digest::{SHA256, SHA512, digest};
use eggmail_core::hex;
use eggmail_dns::TlsaRecord;

use crate::certificate::Certificate;

pub use lookup::{DaneLookup, DaneLookups, TlsaRecords};
pub use verification::{DaneMatch, DaneVerification, verify};

const USAGE_PKIX_AUTHORITY: u8 = 0;
const USAGE_PKIX_END_ENTITY: u8 = 1;
const USAGE_DANE_AUTHORITY: u8 = 2;
const USAGE_DANE_END_ENTITY: u8 = 3;
const SELECTOR_CERTIFICATE: u8 = 0;
const SELECTOR_PUBLIC_KEY: u8 = 1;
const MATCHING_EXACT: u8 = 0;
const MATCHING_SHA256: u8 = 1;
const MATCHING_SHA512: u8 = 2;

pub fn why_unusable(record: &TlsaRecord) -> Option<String> {
    match record.usage {
        USAGE_PKIX_AUTHORITY | USAGE_PKIX_END_ENTITY => {
            return Some(format!(
                "usage {} is not used for SMTP (RFC 7672 section 3.1.3); record ignored",
                record.usage
            ));
        }
        USAGE_DANE_AUTHORITY | USAGE_DANE_END_ENTITY => {}
        usage => return Some(format!("unknown certificate usage {usage}")),
    }

    if record.selector > SELECTOR_PUBLIC_KEY {
        return Some(format!("unknown selector {}", record.selector));
    }

    let length = record.data.len();
    let has_valid_length = match record.matching_type {
        MATCHING_EXACT => length > 0,
        MATCHING_SHA256 => length == 32,
        MATCHING_SHA512 => length == 64,
        matching_type => return Some(format!("unknown matching type {matching_type}")),
    };
    (!has_valid_length)
        .then(|| format!("association data has invalid length {length} for matching type {}", record.matching_type))
}

pub fn presentation(name: &str, record: &TlsaRecord) -> String {
    let TlsaRecord { usage, selector, matching_type, data } = record;
    format!("{name}. IN TLSA ( {usage} {selector} {matching_type} {} )", hex::encode(data))
}

fn matches(certificate: &Certificate, record: &TlsaRecord) -> bool {
    let selected = match record.selector {
        SELECTOR_CERTIFICATE => certificate.encoded(),
        SELECTOR_PUBLIC_KEY => certificate.public_key_info(),
        _ => return false,
    };
    match record.matching_type {
        MATCHING_EXACT => selected == record.data,
        MATCHING_SHA256 => digest(&SHA256, selected).as_ref() == record.data,
        MATCHING_SHA512 => digest(&SHA512, selected).as_ref() == record.data,
        _ => false,
    }
}
