use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::clock::Clock;
use eggmail_core::secrets::{SecretProtector, SecretPurpose};
use eggmail_storage::records::Setting;
use eggmail_storage::stores::config::ConfigStore;

use crate::creation_lease::find_or_create;
use crate::error::Result;
use crate::settings::stored::scalar;

pub struct ServerKey {
    pub setting: &'static str,
    pub lease: &'static str,
    pub purpose: SecretPurpose,
    pub is_usable: fn(&[u8]) -> bool,
    pub make: fn() -> Result<Vec<u8>>,
}

impl ServerKey {
    pub async fn load_or_create(
        &self,
        config: &ConfigStore,
        secrets: &dyn SecretProtector,
        clock: &dyn Clock,
    ) -> Result<Vec<u8>> {
        let find = || async {
            let settings = config.settings(None).await?;
            let stored = settings.iter().find(|setting| setting.key == self.setting && setting.tenant_id.is_none());
            let protected = stored.and_then(|setting| STANDARD.decode(scalar(&setting.value_json)?).ok());
            let key = protected.and_then(|key| secrets.unprotect(&key, self.purpose).ok());
            Ok(key.filter(|key| (self.is_usable)(key)))
        };
        let create = || async {
            let key = (self.make)()?;
            let protected = STANDARD.encode(secrets.protect(&key, self.purpose)?);
            let setting = Setting {
                key: self.setting.to_owned(),
                tenant_id: None,
                value_json: serde_json::Value::String(protected).to_string(),
                updated_at: clock.now(),
            };
            config.set_setting(&setting).await?;
            Ok(key)
        };
        find_or_create(config, clock, self.lease, find, create).await
    }
}
