use std::num::NonZeroU32;

use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use aws_lc_rs::pbkdf2::{self, PBKDF2_HMAC_SHA256};
use aws_lc_rs::rand;
use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use zeroize::Zeroizing;

use super::manifest::BundleSecrets;
use crate::error::{PortabilityError, Result};
use crate::files::in_background;

pub const SHORTEST_PASSPHRASE: usize = 12;
const SCHEME: &str = "pbkdf2-sha256+aes-256-gcm";
const ITERATIONS: u32 = 600_000;
const MOST_ITERATIONS: u32 = 10_000_000;
const SALT_LENGTH: usize = 16;
const KEY_LENGTH: usize = 32;
const DIGEST_KEY_PURPOSE: &str = "digest-key";
const WRONG_PASSPHRASE: &str = "The export passphrase is wrong or the bundle's secrets are damaged.";

pub struct BundleKeys {
    cipher: RandomizedNonceKey,
    digest_key: Zeroizing<Vec<u8>>,
}

impl BundleKeys {
    pub async fn create(passphrase: &str) -> Result<(BundleSecrets, Self)> {
        let mut salt = [0; SALT_LENGTH];
        fill(&mut salt);
        let mut digest_key = Zeroizing::new(vec![0; KEY_LENGTH]);
        fill(&mut digest_key);
        let cipher = cipher_of(passphrase, salt.to_vec(), ITERATIONS).await?;
        let keys = Self { cipher, digest_key };
        let secrets = BundleSecrets {
            scheme: SCHEME.to_owned(),
            iterations: ITERATIONS,
            salt: STANDARD.encode(salt),
            digest_key: STANDARD.encode(keys.seal(&keys.digest_key, DIGEST_KEY_PURPOSE)?),
        };
        Ok((secrets, keys))
    }

    pub async fn open(secrets: &BundleSecrets, passphrase: &str) -> Result<Self> {
        if secrets.scheme != SCHEME || secrets.iterations > MOST_ITERATIONS {
            return Err(PortabilityError::damaged(format!(
                "The bundle's secrets are protected in a way this EggMail does not know ('{}').",
                secrets.scheme
            )));
        }

        let decoded = |text: &str| STANDARD.decode(text).map_err(|_| PortabilityError::damaged(WRONG_PASSPHRASE));
        let (salt, sealed) = (decoded(&secrets.salt)?, decoded(&secrets.digest_key)?);
        let cipher = cipher_of(passphrase, salt, secrets.iterations).await?;
        let digest_key = unseal(&cipher, &sealed, DIGEST_KEY_PURPOSE);
        let digest_key = digest_key.ok_or_else(|| PortabilityError::damaged(WRONG_PASSPHRASE))?;
        Ok(Self { cipher, digest_key })
    }

    pub fn digest_key(&self) -> &[u8] {
        &self.digest_key
    }

    pub fn seal(&self, secret: &[u8], purpose: &str) -> Result<Vec<u8>> {
        let mut sealed = secret.to_vec();
        let nonce = self
            .cipher
            .seal_in_place_append_tag(Aad::from(associated_data(purpose)), &mut sealed)
            .map_err(|_| PortabilityError::failed("A secret cannot be encrypted for the bundle."))?;
        Ok([nonce.as_ref().as_slice(), &sealed].concat())
    }

    pub fn open_secret(&self, sealed: &[u8], purpose: &str) -> Result<Zeroizing<Vec<u8>>> {
        unseal(&self.cipher, sealed, purpose).ok_or_else(|| {
            PortabilityError::damaged("A secret in the bundle cannot be opened (another purpose, or it was changed).")
        })
    }
}

pub(crate) fn check_passphrase(passphrase: &str) -> Result<()> {
    if passphrase.chars().count() >= SHORTEST_PASSPHRASE {
        return Ok(());
    }

    Err(PortabilityError::refused(short_passphrase()))
}

pub(crate) fn short_passphrase() -> String {
    format!("The export passphrase must be at least {SHORTEST_PASSPHRASE} characters.")
}

async fn cipher_of(passphrase: &str, salt: Vec<u8>, iterations: u32) -> Result<RandomizedNonceKey> {
    check_passphrase(passphrase)?;
    let passphrase = Zeroizing::new(passphrase.to_owned());
    in_background(move || {
        let iterations = NonZeroU32::new(iterations).ok_or_else(|| PortabilityError::damaged(WRONG_PASSPHRASE))?;
        let mut key = Zeroizing::new([0; KEY_LENGTH]);
        pbkdf2::derive(PBKDF2_HMAC_SHA256, iterations, &salt, passphrase.as_bytes(), key.as_mut_slice());
        RandomizedNonceKey::new(&AES_256_GCM, key.as_slice())
            .map_err(|_| PortabilityError::failed("The bundle's key cannot be used by the cryptographic library."))
    })
    .await
}

fn unseal(cipher: &RandomizedNonceKey, sealed: &[u8], purpose: &str) -> Option<Zeroizing<Vec<u8>>> {
    let (nonce, sealed) = sealed.split_first_chunk::<NONCE_LEN>()?;
    let mut opened = Zeroizing::new(sealed.to_vec());
    let nonce = Nonce::assume_unique_for_key(*nonce);
    let length = cipher.open_in_place(nonce, Aad::from(associated_data(purpose)), &mut opened).ok()?.len();
    opened.truncate(length);
    Some(opened)
}

fn associated_data(purpose: &str) -> Vec<u8> {
    format!("EggMail.Bundle.v2:{purpose}").into_bytes()
}

fn fill(bytes: &mut [u8]) {
    rand::fill(bytes).expect("the operating system provides random bytes");
}
