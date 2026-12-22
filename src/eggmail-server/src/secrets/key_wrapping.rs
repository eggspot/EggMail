use std::path::Path;

use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use aws_lc_rs::digest::{SHA256, digest};
use aws_lc_rs::hmac::{self, HMAC_SHA256};
use aws_lc_rs::rsa::{
    OAEP_SHA256_MGF1SHA256, OaepPrivateDecryptingKey, OaepPublicEncryptingKey, PrivateDecryptingKey,
};
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::hex;
use eggmail_core::secrets::SecretError;
use eggmail_storage::records::EncryptionKey;
use p12_keystore::{KeyStore, Pkcs12ImportPolicy};
use zeroize::Zeroizing;

use crate::settings::secrets::{KeyProtection, LOCAL_KEY, SecretsSettings};

pub const KEY_LENGTH: usize = 32;
const KEY_ID_LENGTH: usize = 8;
const LOCAL_KEY_VERSION: u8 = 1;
const CERTIFICATE_PURPOSE: &[u8] = b"EggMail.KeyRing.v1";
const UNPROTECTED: &str = "none";
const LOCAL_KEY_LABEL: &str = "localkey:";
const CERTIFICATE_LABEL: &str = "certificate:";
const HOW_TO_CREATE: &str = "Create one with: openssl rand -base64 32";

pub enum KeyWrapper {
    Unprotected,
    LocalKey(LocalKey),
    Certificate(CertificateKey),
}

impl KeyWrapper {
    pub fn of_settings(settings: &SecretsSettings) -> Result<Self, String> {
        match settings.key_protection {
            KeyProtection::None => Ok(Self::Unprotected),
            KeyProtection::Certificate => {
                let path = settings.certificate_path.as_deref().ok_or(
                    "Secrets:CertificatePath is required when Secrets:KeyProtection is Certificate.",
                )?;
                CertificateKey::read(path, settings.certificate_password_file.as_deref()).map(Self::Certificate)
            }
            KeyProtection::Kms if settings.kms_provider.trim().eq_ignore_ascii_case(LOCAL_KEY) => {
                LocalKey::read(settings.kms_key_file.as_deref(), settings.kms_key.as_deref()).map(Self::LocalKey)
            }
            KeyProtection::Kms => Err(format!(
                "Secrets:KmsProvider '{}' is not available. Built in: {LOCAL_KEY}. Cloud key services (AWS KMS, Azure \
                 Key Vault, Google Cloud KMS) are not part of this build (docs/open-questions.md). Use \
                 Secrets:KmsProvider=LocalKey with a key held outside the database, or \
                 Secrets:KeyProtection=Certificate.",
                settings.kms_provider
            )),
        }
    }

    pub fn label(&self) -> String {
        match self {
            Self::Unprotected => UNPROTECTED.to_owned(),
            Self::LocalKey(key) => format!("{LOCAL_KEY_LABEL}{}", key.id),
            Self::Certificate(key) => format!("{CERTIFICATE_LABEL}{}", key.id),
        }
    }

    pub fn wrap(&self, key: &[u8]) -> Result<Vec<u8>, SecretError> {
        match self {
            Self::Unprotected => Ok(key.to_vec()),
            Self::LocalKey(local) => local.wrap(key),
            Self::Certificate(certificate) => certificate.wrap(key),
        }
    }

    pub fn unwrap(&self, stored: &EncryptionKey) -> Result<Zeroizing<Vec<u8>>, String> {
        let (label, id) = (self.label(), stored.key_id);
        let key = match self {
            _ if protection_of(stored) != self.protection() => None,
            Self::Unprotected => Some(Zeroizing::new(stored.wrapped_key.clone())),
            Self::LocalKey(local) => local.unwrap(&stored.wrapped_key),
            Self::Certificate(certificate) => certificate.unwrap(&stored.wrapped_key),
        };
        key.filter(|key| key.len() == KEY_LENGTH).ok_or_else(|| {
            if stored.wrapped_by == label {
                format!("Encryption key {id} (protected by {label}) is damaged or was altered in the database.")
            } else {
                format!(
                    "Encryption key {id} is protected by '{}', but the configuration offers '{label}'. Configure the \
                     original key (a replaced key cannot open the old ring), or restore the database from before the \
                     change.",
                    stored.wrapped_by
                )
            }
        })
    }

    pub fn protection(&self) -> KeyProtection {
        match self {
            Self::Unprotected => KeyProtection::None,
            Self::LocalKey(_) => KeyProtection::Kms,
            Self::Certificate(_) => KeyProtection::Certificate,
        }
    }
}

pub fn protection_of(stored: &EncryptionKey) -> KeyProtection {
    if stored.wrapped_by.starts_with(LOCAL_KEY_LABEL) {
        KeyProtection::Kms
    } else if stored.wrapped_by.starts_with(CERTIFICATE_LABEL) {
        KeyProtection::Certificate
    } else {
        KeyProtection::None
    }
}

pub struct LocalKey {
    id: String,
    cipher: RandomizedNonceKey,
    associated_data: Vec<u8>,
}

impl LocalKey {
    pub fn read(file: Option<&Path>, text: Option<&str>) -> Result<Self, String> {
        let (setting, key) = match (file, text) {
            (Some(path), _) => {
                let content = std::fs::read(path)
                    .map(Zeroizing::new)
                    .map_err(|error| format!("Secrets:KmsKeyFile '{}' cannot be read: {error}", path.display()))?;
                let key = if content.len() == KEY_LENGTH {
                    Some(content)
                } else {
                    std::str::from_utf8(&content).ok().and_then(decode_key)
                };
                ("Secrets:KmsKeyFile", key)
            }
            (None, Some(text)) => ("Secrets:KmsKey", decode_key(text)),
            (None, None) => {
                return Err(format!(
                    "Secrets:KeyProtection=Kms with KmsProvider=LocalKey needs a 32-byte key held outside the \
                     database: set Secrets:KmsKeyFile (a mounted secret file) or Secrets:KmsKey. {HOW_TO_CREATE} > \
                     eggmail-keyring.key"
                ));
            }
        };
        key.and_then(|key| Self::new(&key)).ok_or_else(|| {
            format!(
                "{setting} must hold exactly 32 bytes as base64 (44 characters), hex (64 characters) or raw bytes. \
                 {HOW_TO_CREATE}"
            )
        })
    }

    pub fn new(key: &[u8]) -> Option<Self> {
        if key.len() != KEY_LENGTH {
            return None;
        }

        let tag = hmac::sign(&hmac::Key::new(HMAC_SHA256, key), b"EggMail.KeyRing.KeyId");
        let id = hex::encode(&tag.as_ref()[..KEY_ID_LENGTH]);
        let associated_data = format!("EggMail.KeyRing.v1|{LOCAL_KEY}|{id}").into_bytes();
        Some(Self { cipher: RandomizedNonceKey::new(&AES_256_GCM, key).ok()?, id, associated_data })
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn wrap(&self, key: &[u8]) -> Result<Vec<u8>, SecretError> {
        let mut sealed = key.to_vec();
        let nonce = self
            .cipher
            .seal_in_place_append_tag(Aad::from(&self.associated_data), &mut sealed)
            .map_err(|_| SecretError::Unavailable)?;
        Ok([[LOCAL_KEY_VERSION].as_slice(), nonce.as_ref().as_slice(), &sealed].concat())
    }

    pub fn unwrap(&self, wrapped: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let (nonce, sealed) = wrapped.strip_prefix(&[LOCAL_KEY_VERSION])?.split_first_chunk::<NONCE_LEN>()?;
        let mut sealed = Zeroizing::new(sealed.to_vec());
        let nonce = Nonce::assume_unique_for_key(*nonce);
        let length = self.cipher.open_in_place(nonce, Aad::from(&self.associated_data), &mut sealed).ok()?.len();
        sealed.truncate(length);
        Some(sealed)
    }
}

fn decode_key(text: &str) -> Option<Zeroizing<Vec<u8>>> {
    let text = text.trim();
    let key = if text.len() == KEY_LENGTH * 2 { from_hex(text) } else { None };
    key.or_else(|| STANDARD.decode(text).ok()).filter(|key| key.len() == KEY_LENGTH).map(Zeroizing::new)
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let digits: Vec<u8> = text.chars().map(|c| c.to_digit(16)?.try_into().ok()).collect::<Option<_>>()?;
    Some(digits.chunks_exact(2).map(|pair| pair[0] << 4 | pair[1]).collect())
}

pub struct CertificateKey {
    id: String,
    public_key: OaepPublicEncryptingKey,
    private_key: OaepPrivateDecryptingKey,
}

impl CertificateKey {
    fn read(path: &Path, password_file: Option<&Path>) -> Result<Self, String> {
        let shown = path.display();
        let archive =
            std::fs::read(path).map_err(|error| format!("Secrets:CertificatePath '{shown}' cannot be read: {error}"))?;
        let password = match password_file {
            None => Zeroizing::default(),
            Some(file) => std::fs::read_to_string(file).map(Zeroizing::new).map_err(|error| {
                format!("Secrets:CertificatePasswordFile '{}' cannot be read: {error}", file.display())
            })?,
        };
        let store = KeyStore::from_pkcs12(&archive, password.trim(), Pkcs12ImportPolicy::Relaxed)
            .map_err(|_| format!("Secrets:CertificatePath '{shown}' is not a PKCS#12 file that this password opens."))?;
        let (_, chain) = store
            .private_key_chain()
            .ok_or_else(|| format!("Secrets:CertificatePath '{shown}' holds no private key."))?;
        let certificate = chain
            .certs()
            .first()
            .ok_or_else(|| format!("Secrets:CertificatePath '{shown}' holds no certificate for its private key."))?;
        Self::new(certificate.as_der(), chain.key().as_der())
            .ok_or_else(|| format!("Secrets:CertificatePath '{shown}' must hold an RSA key of 2048 bits or more."))
    }

    fn new(certificate: &[u8], private_key: &[u8]) -> Option<Self> {
        let private_key = PrivateDecryptingKey::from_pkcs8(private_key).ok()?;
        Some(Self {
            id: hex::encode(&digest(&SHA256, certificate).as_ref()[..KEY_ID_LENGTH]),
            public_key: OaepPublicEncryptingKey::new(private_key.public_key()).ok()?,
            private_key: OaepPrivateDecryptingKey::new(private_key).ok()?,
        })
    }

    fn wrap(&self, key: &[u8]) -> Result<Vec<u8>, SecretError> {
        let mut wrapped = vec![0; self.public_key.ciphertext_size()];
        self.public_key
            .encrypt(&OAEP_SHA256_MGF1SHA256, key, &mut wrapped, Some(CERTIFICATE_PURPOSE))
            .map_err(|_| SecretError::Unavailable)?;
        Ok(wrapped)
    }

    fn unwrap(&self, wrapped: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let mut key = Zeroizing::new(vec![0; self.private_key.min_output_size()]);
        let length = self
            .private_key
            .decrypt(&OAEP_SHA256_MGF1SHA256, wrapped, &mut key, Some(CERTIFICATE_PURPOSE))
            .ok()?
            .len();
        key.truncate(length);
        Some(key)
    }
}

pub fn warnings(settings: &SecretsSettings) -> Vec<String> {
    if settings.key_protection != KeyProtection::Kms {
        return Vec::new();
    }

    let mut warnings = Vec::new();
    match &settings.kms_key_file {
        None if settings.kms_key.is_some() => warnings.push(
            "Secrets:KmsKey carries the key that protects the key ring in the process environment, where anyone who \
             can read it (docker inspect, /proc, crash dumps) has it. Prefer Secrets:KmsKeyFile with a mounted secret."
                .to_owned(),
        ),
        Some(path) if is_readable_by_others(path) => warnings.push(format!(
            "Secrets:KmsKeyFile '{}' is readable by other users. Make it readable by the EggMail user only (chmod \
             600).",
            path.display()
        )),
        _ => {}
    }

    warnings
}

#[cfg(unix)]
fn is_readable_by_others(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;

    std::fs::metadata(path).is_ok_and(|file| file.permissions().mode() & 0o066 != 0)
}

#[cfg(not(unix))]
fn is_readable_by_others(_path: &Path) -> bool {
    false
}
