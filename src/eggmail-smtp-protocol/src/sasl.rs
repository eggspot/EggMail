use std::fmt;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

pub const MAX_CREDENTIAL_BYTES: usize = 1024;

const MAX_ENCODED_LENGTH: usize = 2 * MAX_CREDENTIAL_BYTES;

#[derive(Clone, PartialEq, Eq)]
pub struct PlainCredentials {
    pub authorization_id: String,
    pub user_name: String,
    pub password: String,
}

impl PlainCredentials {
    pub fn parse(response: &[u8]) -> Option<Self> {
        if response.len() > MAX_CREDENTIAL_BYTES {
            return None;
        }

        let mut fields = std::str::from_utf8(response).ok()?.split('\0');
        let (authorization_id, user_name, password) = (fields.next()?, fields.next()?, fields.next()?);
        if fields.next().is_some() || user_name.is_empty() || password.is_empty() {
            return None;
        }

        Some(Self {
            authorization_id: authorization_id.to_owned(),
            user_name: user_name.to_owned(),
            password: password.to_owned(),
        })
    }

    pub fn initial_response(&self) -> String {
        encode_base64(&format!("{}\0{}\0{}", self.authorization_id, self.user_name, self.password))
    }
}

impl fmt::Debug for PlainCredentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PlainCredentials").field("user_name", &self.user_name).finish_non_exhaustive()
    }
}

pub fn encode_base64(text: &str) -> String {
    STANDARD.encode(text)
}

pub fn decode_base64(text: &str) -> Option<Vec<u8>> {
    if text.len() > MAX_ENCODED_LENGTH {
        return None;
    }

    STANDARD.decode(text).ok()
}
