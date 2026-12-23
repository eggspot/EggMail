#[cfg(test)]
mod tests;

use base64::Engine;
use base64::alphabet::IMAP_MUTF7;
use base64::engine::general_purpose::{GeneralPurpose, NO_PAD};

const MODIFIED_BASE64: GeneralPurpose = GeneralPurpose::new(&IMAP_MUTF7, NO_PAD);

pub fn decode(name: &str) -> Option<String> {
    let mut decoded = String::with_capacity(name.len());
    let mut rest = name;
    while let Some((plain, encoded)) = rest.split_once('&') {
        decoded.push_str(plain);
        let (shifted, after) = encoded.split_once('-')?;
        if shifted.is_empty() {
            decoded.push('&');
        } else {
            decoded.push_str(&decode_shifted(shifted)?);
        }

        rest = after;
    }

    decoded.push_str(rest);
    Some(decoded)
}

fn decode_shifted(shifted: &str) -> Option<String> {
    let bytes = MODIFIED_BASE64.decode(shifted).ok()?;
    let unit_of = |pair: &[u8]| pair.try_into().ok().map(u16::from_be_bytes);
    let units: Vec<u16> = bytes.chunks(2).map(unit_of).collect::<Option<_>>()?;
    String::from_utf16(&units).ok()
}

pub fn encode(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len());
    let mut rest = name;
    while let Some(c) = rest.chars().next() {
        if is_plain(c) {
            encoded.push(c);
            if c == '&' {
                encoded.push('-');
            }

            rest = &rest[c.len_utf8()..];
        } else {
            let length = rest.find(is_plain).unwrap_or(rest.len());
            let bytes: Vec<u8> = rest[..length].encode_utf16().flat_map(u16::to_be_bytes).collect();
            encoded.push('&');
            MODIFIED_BASE64.encode_string(bytes, &mut encoded);
            encoded.push('-');
            rest = &rest[length..];
        }
    }

    encoded
}

fn is_plain(c: char) -> bool {
    matches!(c, ' '..='~')
}
