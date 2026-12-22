use base64::Engine as _;
use base64::alphabet;
use base64::engine::{GeneralPurpose, GeneralPurposeConfig};

use crate::tag_list::is_whitespace;

const MAX_DECIMAL_DIGITS: usize = 15;
const BASE64: GeneralPurpose =
    GeneralPurpose::new(&alphabet::STANDARD, GeneralPurposeConfig::new().with_decode_allow_trailing_bits(true));

pub fn has_whitespace(value: &[u8]) -> bool {
    value.iter().any(|b| is_whitespace(*b))
}

pub fn without_whitespace(value: &[u8]) -> String {
    value.iter().filter(|b| !is_whitespace(**b)).map(|b| char::from(*b)).collect()
}

pub fn lowercase(value: &[u8]) -> String {
    without_whitespace(value).to_ascii_lowercase()
}

pub fn decimal(value: &[u8]) -> Option<u64> {
    if value.is_empty() || value.len() > MAX_DECIMAL_DIGITS {
        return None;
    }

    value.iter().try_fold(0_u64, |number, b| b.is_ascii_digit().then(|| number * 10 + u64::from(b - b'0')))
}

pub fn base64(value: &[u8], max_decoded_length: usize) -> Option<Vec<u8>> {
    let max_encoded_length = max_decoded_length.div_ceil(3) * 4;
    let encoded: Vec<u8> =
        value.iter().copied().filter(|b| !is_whitespace(*b)).take(max_encoded_length + 1).collect();
    if encoded.len() > max_encoded_length {
        return None;
    }

    BASE64.decode(encoded).ok().filter(|decoded| decoded.len() <= max_decoded_length)
}

pub fn quoted_printable(value: &[u8]) -> Option<String> {
    let mut decoded = Vec::with_capacity(value.len());
    let mut rest = value;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        if byte == b'=' {
            let (digits, after) = rest.split_first_chunk::<2>()?;
            decoded.push(hex_digit(digits[0])? << 4 | hex_digit(digits[1])?);
            rest = after;
        } else if !is_whitespace(byte) {
            decoded.push(byte);
        }
    }

    String::from_utf8(decoded).ok()
}

pub fn encode_quoted_printable(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len() + 8);
    for byte in text.bytes() {
        if byte.is_ascii_graphic() && !matches!(byte, b';' | b'=' | b'|') {
            encoded.push(char::from(byte));
        } else {
            encoded.push_str(&format!("={byte:02X}"));
        }
    }

    encoded
}

pub fn colon_list(value: &[u8]) -> impl Iterator<Item = &[u8]> {
    value.split(|b| *b == b':').map(<[u8]>::trim_ascii).filter(|item| !item.is_empty())
}

fn hex_digit(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16).and_then(|digit| u8::try_from(digit).ok())
}
