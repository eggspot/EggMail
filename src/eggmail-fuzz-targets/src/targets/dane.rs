use std::sync::LazyLock;

use aws_lc_rs::digest::{SHA256, SHA512, digest};
use eggmail_dns::TlsaRecord;
use eggmail_testkit::CertificateRequest;
use eggmail_tls::dane::{DaneMatch, presentation, verify, why_unusable};
use eggmail_tls::{Certificate, TlsFailure};
use time::OffsetDateTime;
use time::macros::datetime;

const NOW: OffsetDateTime = datetime!(2026-10-12 12:00 UTC);
const RECORD_NAME: &str = "_25._tcp.mx.example.com";
const MX_NAMES: [&str; 4] = ["mx.example.com", "a.mx.example.net", "other.example", "b.a.mx.example.net"];
const NAMES_OF_THE_LEAF: [&str; 2] = ["mx.example.com", "*.mx.example.net"];
const MX_NAMES_OF_THE_LEAF: [&str; 2] = [MX_NAMES[0], MX_NAMES[1]];
const AUTHORITY: &str = "Fuzz DANE Authority";
const MAX_RECORDS: usize = 8;
const RECORD_HEAD: usize = 4;
const USAGE_AUTHORITY: u8 = 2;
const USAGE_END_ENTITY: u8 = 3;
const SELECTOR_CERTIFICATE: u8 = 0;
const MATCHING_EXACT: u8 = 0;

static CERTIFICATES: LazyLock<Certificates> = LazyLock::new(Certificates::issue);

struct Certificates {
    authority: Certificate,
    leaf: Certificate,
    expired_leaf: Certificate,
    unrelated: Certificate,
}

impl Certificates {
    fn issue() -> Self {
        let (start, end) = (datetime!(2020-01-01 0:00 UTC), datetime!(2035-01-01 0:00 UTC));
        let authority = CertificateRequest::for_authority(AUTHORITY).valid(start, end).self_signed();
        let unrelated = CertificateRequest::for_authority(AUTHORITY).valid(start, end).self_signed();
        let leaf = |start, end| {
            let issued = CertificateRequest::for_hosts(&NAMES_OF_THE_LEAF).valid(start, end).signed_by(&authority);
            parsed(&issued.encoded)
        };
        Self {
            leaf: leaf(datetime!(2026-01-01 0:00 UTC), datetime!(2030-01-01 0:00 UTC)),
            expired_leaf: leaf(datetime!(2024-01-01 0:00 UTC), datetime!(2025-01-01 0:00 UTC)),
            authority: parsed(&authority.encoded),
            unrelated: parsed(&unrelated.encoded),
        }
    }
}

fn parsed(encoded: &[u8]) -> Certificate {
    Certificate::parse(encoded).expect("a certificate that was just issued")
}

struct Scene {
    leaf: &'static Certificate,
    has_expired: bool,
    mx_name: &'static str,
    presented: Vec<Certificate>,
    records: Vec<TlsaRecord>,
    genuine: Vec<TlsaRecord>,
}

impl Scene {
    fn read(input: &[u8]) -> Self {
        let certificates = &*CERTIFICATES;
        let (flags, mut rest) = input.split_first().map_or((0, input), |(flags, rest)| (*flags, rest));
        let has_expired = flags & 1 != 0;
        let leaf = if has_expired { &certificates.expired_leaf } else { &certificates.leaf };
        let mut scene = Self {
            leaf,
            has_expired,
            mx_name: MX_NAMES[usize::from((flags >> 1) & 3)],
            presented: vec![leaf.clone()],
            records: Vec::new(),
            genuine: Vec::new(),
        };
        if flags & 8 == 0 {
            scene.presented.push(certificates.authority.clone());
        }

        while rest.len() > RECORD_HEAD && scene.records.len() < MAX_RECORDS {
            let (head, after) = rest.split_at(RECORD_HEAD);
            rest = scene.add([head[0], head[1], head[2]], head[3], after);
        }

        scene
    }

    fn add<'i>(&mut self, parameters: [u8; 3], source: u8, rest: &'i [u8]) -> &'i [u8] {
        let from = match source % 5 {
            0 => {
                let (data, rest) = take_with_length(rest);
                self.records.push(record(parameters, data.to_vec()));
                return rest;
            }
            4 => {
                let (encoded, rest) = take_with_length(rest);
                self.presented.extend(Certificate::parse(encoded));
                return rest;
            }
            1 => self.leaf,
            2 => &CERTIFICATES.authority,
            _ => &CERTIFICATES.unrelated,
        };
        let is_from_the_chain = source % 5 != 3;
        let (damage, rest) = rest.split_first().expect("a byte after the head of a record");
        let mut record = record(parameters, association_data(from, parameters));
        if !record.data.is_empty() {
            let at = usize::from(*damage) % record.data.len();
            record.data[at] ^= damage;
            if is_from_the_chain && (*damage == 0 || still_holds_the_key_of(from, &record)) {
                self.genuine.push(record.clone());
            }
        }

        self.records.push(record);
        rest
    }

    fn check_match(&self, found: &DaneMatch) {
        assert!([USAGE_AUTHORITY, USAGE_END_ENTITY].contains(&found.usage), "a record of usage {}", found.usage);
        let is_genuine = self.genuine.iter().any(|record| {
            [record.usage, record.selector, record.matching_type]
                == [found.usage, found.selector, found.matching_type]
                && why_unusable(record).is_none()
        });
        assert!(is_genuine, "{found:?} does not come from the real chain");
        if found.usage == USAGE_AUTHORITY {
            assert!(!self.has_expired, "an authority record accepted an expired certificate");
            assert!(MX_NAMES_OF_THE_LEAF.contains(&self.mx_name), "accepted for the host {}", self.mx_name);
        }
    }
}

fn record([usage, selector, matching_type]: [u8; 3], data: Vec<u8>) -> TlsaRecord {
    TlsaRecord { usage, selector, matching_type, data }
}

fn take_with_length(input: &[u8]) -> (&[u8], &[u8]) {
    match input {
        [high, low, rest @ ..] => rest.split_at(rest.len().min(usize::from(u16::from_be_bytes([*high, *low])))),
        _ => (&[], &[]),
    }
}

fn association_data(certificate: &Certificate, [_, selector, matching_type]: [u8; 3]) -> Vec<u8> {
    let selected = match selector {
        SELECTOR_CERTIFICATE => certificate.encoded(),
        1 => certificate.public_key_info(),
        _ => return Vec::new(),
    };
    match matching_type {
        MATCHING_EXACT => selected.to_vec(),
        1 => digest(&SHA256, selected).as_ref().to_vec(),
        2 => digest(&SHA512, selected).as_ref().to_vec(),
        _ => Vec::new(),
    }
}

fn still_holds_the_key_of(certificate: &Certificate, record: &TlsaRecord) -> bool {
    if record.matching_type != MATCHING_EXACT {
        return false;
    }

    if record.selector != SELECTOR_CERTIFICATE {
        return CERTIFICATES.leaf.is_signed_by(&record.data);
    }

    Certificate::parse(&record.data).is_some_and(|damaged| {
        damaged.public_key_info() == certificate.public_key_info() && damaged.subject() == certificate.subject()
    })
}

pub(crate) fn run(input: &[u8]) {
    let scene = Scene::read(input);
    let names = [scene.mx_name.to_owned()];
    let verification = verify(&scene.records, scene.leaf, &scene.presented, &names, NOW);
    assert!(!verification.notes.is_empty(), "a verification without any note");
    if !scene.records.iter().any(|record| why_unusable(record).is_none()) {
        assert_eq!(verification.result, Err(TlsFailure::TlsaInvalid), "there is no usable record");
    }

    for record in &scene.records {
        assert!(!presentation(RECORD_NAME, record).is_empty());
    }

    if let Ok(found) = &verification.result {
        scene.check_match(found);
    }
}
