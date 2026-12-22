use std::sync::Arc;

use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::hmac;
use eggmail_core::hex;
use eggmail_mime::editor::MessageHeaderEditor;
use eggmail_mime::error::MimeError;
use eggmail_mime::header_list::{HeaderList, trim_blanks};

use crate::key_ring::KeyRing;

pub const HEADER_NAME: &str = "X-EggMail-Hops";
pub const MAX_HOPS: u16 = 3;

const SIGNED_PREFIX: &str = "EggMail.Hops.v1";
const SIGNATURE_LENGTH: usize = 16;
const MAX_COUNT_DIGITS: usize = 3;

#[derive(Debug, Clone)]
pub struct ForwardHopMarker {
    ring: Arc<KeyRing>,
}

impl ForwardHopMarker {
    pub fn new(ring: Arc<KeyRing>) -> Self {
        Self { ring }
    }

    pub fn body_hash(body: &[u8]) -> String {
        hex::encode(digest(&SHA256, body).as_ref())
    }

    pub fn value(&self, hops: u16, body_hash: &str) -> String {
        let keys = self.ring.current();
        format!("{hops}; {}", signature(&keys.active().forward_hops, &signed_text(hops, body_hash)))
    }

    pub fn verify(&self, field_value: &str, body_hash: &str) -> Option<u16> {
        let (count, given) = field_value.split_once(';')?;
        let hops = parse_count(count.trim())?;
        let given = given.trim().to_ascii_lowercase();
        if given.len() != SIGNATURE_LENGTH {
            return None;
        }

        let mac = decode_signature(&given)?;
        let is_ours = self.ring.current().any_key_signed(
            |key| &key.forward_hops,
            signed_text(hops, body_hash).as_bytes(),
            &mac,
        );
        is_ours.then_some(hops)
    }

    pub fn read_valid_hops(&self, message: &[u8]) -> u16 {
        let headers = HeaderList::parse(message);
        let mut markers = headers.iter().filter(|header| {
            !header.is_malformed() && trim_blanks(header.name_bytes()).eq_ignore_ascii_case(HEADER_NAME.as_bytes())
        });
        let Some(first) = markers.next() else {
            return 0;
        };
        let body_hash = Self::body_hash(headers.body());
        std::iter::once(first)
            .chain(markers)
            .filter_map(|header| self.verify(&header.value(), &body_hash))
            .max()
            .unwrap_or(0)
    }

    pub fn apply(&self, message: &[u8], hops: u16) -> Result<Vec<u8>, MimeError> {
        let body_hash = Self::body_hash(HeaderList::parse(message).body());
        let value = self.value(hops, &body_hash);
        let mut editor = MessageHeaderEditor::new(message);
        editor.remove(HEADER_NAME)?.prepend(HEADER_NAME, &value, false)?;
        Ok(editor.to_bytes())
    }
}

fn signed_text(hops: u16, body_hash: &str) -> String {
    format!("{SIGNED_PREFIX}\n{hops}\n{body_hash}")
}

fn signature(key: &hmac::Key, text: &str) -> String {
    let mut signature = hex::encode(hmac::sign(key, text.as_bytes()).as_ref());
    signature.truncate(SIGNATURE_LENGTH);
    signature
}

fn parse_count(text: &str) -> Option<u16> {
    let has_only_digits = text.bytes().all(|byte| byte.is_ascii_digit());
    if text.len() > MAX_COUNT_DIGITS || !has_only_digits {
        return None;
    }

    text.parse().ok().filter(|hops| *hops >= 1)
}

fn decode_signature(text: &str) -> Option<[u8; SIGNATURE_LENGTH / 2]> {
    let has_only_digits = text.bytes().all(|byte| byte.is_ascii_hexdigit());
    if !has_only_digits {
        return None;
    }

    u64::from_str_radix(text, 16).ok().map(u64::to_be_bytes)
}
