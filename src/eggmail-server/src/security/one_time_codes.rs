use aws_lc_rs::constant_time::verify_slices_are_equal;
use aws_lc_rs::{hmac, rand};
use time::OffsetDateTime;
use url::form_urlencoded::byte_serialize;

use super::api_keys::digest_of;

const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
const SECRET_BYTES: usize = 20;
const SECONDS: i64 = 30;
const DIGITS: u32 = 1_000_000;
const STEPS_AROUND: i64 = 1;
const RECOVERY_CODES: usize = 10;
const RECOVERY_CODE_BYTES: usize = 10;

pub struct AuthenticatorSecret(Vec<u8>);

impl AuthenticatorSecret {
    pub fn generate() -> Self {
        let mut bytes = vec![0; SECRET_BYTES];
        rand::fill(&mut bytes).expect("the operating system provides random bytes");
        Self(bytes)
    }

    pub fn of_bytes(bytes: Vec<u8>) -> Self {
        Self(bytes)
    }

    pub fn parse(text: &str) -> Option<Self> {
        let bytes = of_base32(text)?;
        (bytes.len() == SECRET_BYTES).then_some(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn to_text(&self) -> String {
        to_base32(&self.0)
    }

    pub fn address(&self, issuer: &str, user_name: &str) -> String {
        let encoded = |text: &str| byte_serialize(text.as_bytes()).collect::<String>().replace('+', "%20");
        let (issuer, user_name) = (encoded(issuer), encoded(user_name));
        format!("otpauth://totp/{issuer}:{user_name}?secret={}&issuer={issuer}", self.to_text())
    }

    pub fn code_at(&self, step: i64) -> String {
        let key = hmac::Key::new(hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY, &self.0);
        let tag = hmac::sign(&key, &step.to_be_bytes());
        let tag = tag.as_ref();
        let start = usize::from(tag[tag.len() - 1] & 0x0f);
        let number = u32::from_be_bytes([tag[start] & 0x7f, tag[start + 1], tag[start + 2], tag[start + 3]]);
        format!("{:06}", number % DIGITS)
    }

    pub fn step_of(&self, code: &str, now: OffsetDateTime) -> Option<i64> {
        let typed: String = code.chars().filter(char::is_ascii_digit).collect();
        let current = now.unix_timestamp().div_euclid(SECONDS);
        (current - STEPS_AROUND..=current + STEPS_AROUND)
            .find(|step| verify_slices_are_equal(self.code_at(*step).as_bytes(), typed.as_bytes()).is_ok())
    }
}

pub fn recovery_codes() -> Vec<String> {
    let new_code = |_| {
        let mut bytes = [0; RECOVERY_CODE_BYTES];
        rand::fill(&mut bytes).expect("the operating system provides random bytes");
        let text = to_base32(&bytes).to_lowercase();
        let parts: Vec<&str> = [0, 4, 8, 12].iter().map(|start| &text[*start..start + 4]).collect();
        parts.join("-")
    };
    (0..RECOVERY_CODES).map(new_code).collect()
}

pub fn digest_of_recovery_code(code: &str) -> Vec<u8> {
    let plain: String = code.chars().filter(char::is_ascii_alphanumeric).collect();
    digest_of(&plain.to_lowercase())
}

fn to_base32(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let (mut buffer, mut bits) = (0_u32, 0);
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            text.push(char::from(ALPHABET[(buffer >> bits & 31) as usize]));
        }

        buffer &= (1 << bits) - 1;
    }

    if bits > 0 {
        text.push(char::from(ALPHABET[(buffer << (5 - bits) & 31) as usize]));
    }

    text
}

fn of_base32(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::with_capacity(text.len() * 5 / 8);
    let (mut buffer, mut bits) = (0_u32, 0);
    for character in text.bytes().filter(|byte| !matches!(byte, b' ' | b'-' | b'=')) {
        let value = ALPHABET.iter().position(|known| known.eq_ignore_ascii_case(&character))?;
        buffer = (buffer << 5) | u32::try_from(value).ok()?;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            bytes.push((buffer >> bits & 0xff) as u8);
            buffer &= (1 << bits) - 1;
        }
    }

    Some(bytes)
}

#[cfg(test)]
mod tests;
