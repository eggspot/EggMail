use std::error::Error;
use std::fmt;

use aws_lc_rs::{hmac, rand};
use base64::Engine;
use base64::prelude::BASE64_STANDARD;
use eggmail_core::{SecretError, SecretProtector, SecretPurpose};
use eggmail_storage::records::WebhookEndpoint;

const PREFIX: &str = "whsec_";
const GENERATED_KEY_BYTES: usize = 24;

#[derive(Clone)]
pub struct SigningSecret {
    key: hmac::Key,
}

impl SigningSecret {
    pub fn generate_text() -> String {
        let mut key = [0; GENERATED_KEY_BYTES];
        rand::fill(&mut key).expect("the operating system provides random bytes");
        format!("{PREFIX}{}", BASE64_STANDARD.encode(key))
    }

    pub fn parse(text: &str) -> Result<Self, InvalidSigningSecret> {
        let encoded = text.strip_prefix(PREFIX).unwrap_or(text);
        let key = BASE64_STANDARD.decode(encoded).map_err(|_| InvalidSigningSecret)?;
        Ok(Self { key: hmac::Key::new(hmac::HMAC_SHA256, &key) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSigningSecret;

impl fmt::Display for InvalidSigningSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the signing secret is not base64")
    }
}

impl Error for InvalidSigningSecret {}

pub fn sign(webhook_id: &str, unix_seconds: i64, payload: &[u8], secrets: &[SigningSecret]) -> String {
    let signed_head = format!("{webhook_id}.{unix_seconds}.");
    let signatures: Vec<String> = secrets
        .iter()
        .map(|secret| {
            let mut context = hmac::Context::with_key(&secret.key);
            context.update(signed_head.as_bytes());
            context.update(payload);
            format!("v1,{}", BASE64_STANDARD.encode(context.sign()))
        })
        .collect();
    signatures.join(" ")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnreadableSecrets {
    Protected(SecretError),
    Invalid,
}

impl UnreadableSecrets {
    pub fn is_temporary(self) -> bool {
        self == Self::Protected(SecretError::Unavailable)
    }
}

impl fmt::Display for UnreadableSecrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Protected(error) => fmt::Display::fmt(error, f),
            Self::Invalid => fmt::Display::fmt(&InvalidSigningSecret, f),
        }
    }
}

impl Error for UnreadableSecrets {}

pub fn signing_secrets_of(
    endpoint: &WebhookEndpoint,
    protector: &dyn SecretProtector,
) -> Result<Vec<SigningSecret>, UnreadableSecrets> {
    let text = protector
        .unprotect(&endpoint.secret_protected, SecretPurpose::WebhookSecret)
        .map_err(UnreadableSecrets::Protected)?;
    let text = str::from_utf8(&text).map_err(|_| UnreadableSecrets::Invalid)?;
    let secrets: Result<Vec<_>, _> = text.split_ascii_whitespace().map(SigningSecret::parse).collect();
    secrets.ok().filter(|secrets| !secrets.is_empty()).ok_or(UnreadableSecrets::Invalid)
}
