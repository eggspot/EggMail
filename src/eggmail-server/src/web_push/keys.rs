use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair as _};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use eggmail_core::clock::Clock;
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_storage::records::Setting;
use eggmail_storage::stores::config::ConfigStore;
use serde_json::json;
use time::{Duration, OffsetDateTime};
use url::Url;

use crate::creation_lease::find_or_create;
use crate::error::{Result, ServerError};
use crate::settings::stored::scalar;

pub const KEY_SETTING: &str = "web-push.key";
const LEASE_NAME: &str = "web-push-key";
const VALID_FOR: Duration = Duration::hours(12);

pub struct PushKeys {
    pair: EcdsaKeyPair,
    contact: String,
}

impl PushKeys {
    pub async fn load_or_create(
        config: &ConfigStore,
        secrets: &dyn SecretProtector,
        clock: &dyn Clock,
        host_name: &str,
    ) -> Result<Self> {
        let find = || async {
            let settings = config.settings(None).await?;
            let stored = settings.iter().find(|setting| setting.key == KEY_SETTING && setting.tenant_id.is_none());
            let protected = stored.and_then(|setting| STANDARD.decode(scalar(&setting.value_json)?).ok());
            Ok(protected.and_then(|key| secrets.unprotect(&key, SecretPurpose::PushKey).ok()))
        };
        let create = || async {
            let key = new_key()?;
            let protected = STANDARD.encode(secrets.protect(&key, SecretPurpose::PushKey)?);
            let setting = Setting {
                key: KEY_SETTING.to_owned(),
                tenant_id: None,
                value_json: serde_json::Value::String(protected).to_string(),
                updated_at: clock.now(),
            };
            config.set_setting(&setting).await?;
            Ok(key)
        };
        let key = find_or_create(config, clock, LEASE_NAME, find, create).await?;
        Self::of_key(&key, host_name)
    }

    pub fn of_key(pkcs8: &[u8], host_name: &str) -> Result<Self> {
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8)
            .map_err(|error| ServerError::new("the key for browser notifications cannot be read").caused_by(error))?;
        Ok(Self { pair, contact: format!("mailto:postmaster@{host_name}") })
    }

    pub fn public_key(&self) -> &[u8] {
        self.pair.public_key().as_ref()
    }

    pub fn authorization_for(&self, endpoint: &Url, now: OffsetDateTime) -> Result<String> {
        let claims = json!({
            "aud": endpoint.origin().ascii_serialization(),
            "exp": (now + VALID_FOR).unix_timestamp(),
            "sub": self.contact,
        });
        let header = URL_SAFE_NO_PAD.encode(r#"{"typ":"JWT","alg":"ES256"}"#);
        let signed = format!("{header}.{}", URL_SAFE_NO_PAD.encode(claims.to_string()));
        let signature = self.pair.sign(&SystemRandom::new(), signed.as_bytes()).map_err(ServerError::of)?;
        let (signature, key) = (URL_SAFE_NO_PAD.encode(signature), URL_SAFE_NO_PAD.encode(self.public_key()));
        Ok(format!("vapid t={signed}.{signature}, k={key}"))
    }
}

pub fn new_key() -> Result<Vec<u8>> {
    let key = EcdsaKeyPair::generate(&ECDSA_P256_SHA256_FIXED_SIGNING).map_err(ServerError::of)?;
    Ok(key.to_pkcs8v1().map_err(ServerError::of)?.as_ref().to_vec())
}

#[cfg(test)]
mod tests;
