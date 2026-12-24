use std::collections::BTreeMap;

use aws_lc_rs::aead::{AES_256_GCM, Aad, NONCE_LEN, Nonce, RandomizedNonceKey};
use aws_lc_rs::rand;
use eggmail_core::clock::Clock;
use eggmail_core::secrets::{SecretError, SecretProtector, SecretPurpose};
use eggmail_storage::records::EncryptionKey;
use eggmail_storage::stores::config::ConfigStore;
use zeroize::Zeroizing;

use super::key_wrapping::{KEY_LENGTH, KeyWrapper, protection_of};
use crate::creation_lease::find_or_create;
use crate::error::{Result, ServerError};
use crate::settings::secrets::KeyProtection;

const FORMAT_VERSION: u8 = 1;
const KEY_ID_LENGTH: usize = size_of::<i64>();
const FIRST_KEY_ID: i64 = 1;
const LEASE_NAME: &str = "encryption-key";
const HOW_TO_CHANGE: &str = "Changing Secrets:KeyProtection on a ring that already holds keys is not supported unless \
                             the ring is protected again (mta secrets rewrap), or restore the previous configuration.";

pub struct SecretKeyRing {
    keys: BTreeMap<i64, RandomizedNonceKey>,
}

impl SecretKeyRing {
    pub async fn open(config: &ConfigStore, wrapper: &KeyWrapper, clock: &dyn Clock) -> Result<Self> {
        let find = || async {
            let stored = config.encryption_keys().await?;
            Ok((!stored.is_empty()).then_some(stored))
        };
        let create = || async {
            let mut key = Zeroizing::new([0; KEY_LENGTH]);
            rand::fill(key.as_mut_slice()).map_err(|_| SecretError::Unavailable)?;
            let stored = EncryptionKey {
                key_id: FIRST_KEY_ID,
                wrapped_key: wrapper.wrap(key.as_slice())?,
                wrapped_by: wrapper.label(),
                created_at: clock.now(),
            };
            config.add_encryption_key(&stored).await?;
            Ok(vec![stored])
        };
        Self::of_stored(&find_or_create(config, clock, LEASE_NAME, find, create).await?, wrapper)
    }

    pub fn of_stored(stored: &[EncryptionKey], wrapper: &KeyWrapper) -> Result<Self> {
        let offered = wrapper.protection();
        let misfit = stored.iter().map(protection_of).find(|used| *used != KeyProtection::None && *used != offered);
        if let Some(used) = misfit {
            let how =
                if used == KeyProtection::Kms { "wrapped by an external key" } else { "encrypted with a certificate" };
            return Err(ServerError::new(format!(
                "The key ring holds keys {how}, but Secrets:KeyProtection is {}: they cannot be read, and the secrets \
                 they protect (DKIM keys, TLS keys, webhook secrets) would be lost. {HOW_TO_CHANGE}",
                offered.name()
            )));
        }

        let mut keys = BTreeMap::new();
        for key in stored {
            let is_plain = protection_of(key) == KeyProtection::None;
            let plain = if is_plain { KeyWrapper::Unprotected.unwrap(key) } else { wrapper.unwrap(key) };
            let cipher = RandomizedNonceKey::new(&AES_256_GCM, &plain.map_err(ServerError::new)?)
                .map_err(|_| ServerError::new("The key ring cannot be used by the cryptographic library."))?;
            keys.insert(key.key_id, cipher);
        }

        Ok(Self { keys })
    }

    pub fn active_id(&self) -> Option<i64> {
        self.keys.last_key_value().map(|(id, _)| *id)
    }
}

impl SecretProtector for SecretKeyRing {
    fn protect(&self, plaintext: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        let (id, key) = self.keys.last_key_value().ok_or(SecretError::Unavailable)?;
        let mut sealed = plaintext.to_vec();
        let nonce = key
            .seal_in_place_append_tag(Aad::from(associated_data(*id, purpose)), &mut sealed)
            .map_err(|_| SecretError::Unavailable)?;
        Ok([[FORMAT_VERSION].as_slice(), &id.to_be_bytes(), nonce.as_ref().as_slice(), &sealed].concat())
    }

    fn unprotect(&self, protected: &[u8], purpose: SecretPurpose) -> Result<Vec<u8>, SecretError> {
        let parts = protected.strip_prefix(&[FORMAT_VERSION]).and_then(|rest| {
            let (id, rest) = rest.split_first_chunk::<KEY_ID_LENGTH>()?;
            let (nonce, sealed) = rest.split_first_chunk::<NONCE_LEN>()?;
            Some((i64::from_be_bytes(*id), *nonce, sealed))
        });
        let (id, nonce, sealed) = parts.ok_or(SecretError::Damaged)?;
        let key = self.keys.get(&id).ok_or(SecretError::UnknownKey)?;
        let mut opened = sealed.to_vec();
        let length = key
            .open_in_place(Nonce::assume_unique_for_key(nonce), Aad::from(associated_data(id, purpose)), &mut opened)
            .map_err(|_| SecretError::Damaged)?
            .len();
        opened.truncate(length);
        Ok(opened)
    }
}

fn associated_data(key_id: i64, purpose: SecretPurpose) -> Vec<u8> {
    [key_id.to_be_bytes().as_slice(), purpose.name().as_bytes()].concat()
}

pub fn is_protected_at_rest(protection: KeyProtection, stored: &[EncryptionKey]) -> bool {
    protection != KeyProtection::None && unprotected_keys(stored) == 0
}

pub fn unprotected_keys(stored: &[EncryptionKey]) -> usize {
    stored.iter().filter(|key| protection_of(key) == KeyProtection::None).count()
}

pub fn warning(protection: KeyProtection, stored: &[EncryptionKey]) -> Option<String> {
    let count = unprotected_keys(stored);
    (count > 0 && protection != KeyProtection::None).then(|| {
        format!(
            "The key ring still holds {count} unprotected key(s) from before Secrets:KeyProtection={} was set. Secrets \
             protected by them are only as safe as the database. Run 'mta secrets rewrap' to protect them.",
            protection.name()
        )
    })
}
