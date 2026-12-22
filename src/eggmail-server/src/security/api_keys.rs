use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::rand;
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;

const PREFIX: &str = "egm_";
const ID_BYTES: usize = 6;
const SECRET_BYTES: usize = 32;
const ID_LENGTH: usize = 8;
const SECRET_LENGTH: usize = 43;
const TOKEN_LENGTH: usize = PREFIX.len() + ID_LENGTH + 1 + SECRET_LENGTH;

pub struct NewApiKey {
    pub token: String,
    pub display_prefix: String,
    pub digest: Vec<u8>,
}

pub fn generate() -> NewApiKey {
    let display_prefix = format!("{PREFIX}{}", random_text::<ID_BYTES>());
    let token = format!("{display_prefix}_{}", random_text::<SECRET_BYTES>());
    NewApiKey { digest: digest_of(&token), token, display_prefix }
}

pub fn digest_of(token: &str) -> Vec<u8> {
    digest(&SHA256, token.as_bytes()).as_ref().to_vec()
}

pub fn looks_like_key(token: &str) -> bool {
    let is_key_text = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_');
    token.len() == TOKEN_LENGTH
        && token.starts_with(PREFIX)
        && token.as_bytes()[PREFIX.len() + ID_LENGTH] == b'_'
        && token.bytes().all(is_key_text)
}

pub(crate) fn random_text<const BYTES: usize>() -> String {
    let mut bytes = [0; BYTES];
    rand::fill(&mut bytes).expect("the operating system provides random bytes");
    URL_SAFE_NO_PAD.encode(bytes)
}
