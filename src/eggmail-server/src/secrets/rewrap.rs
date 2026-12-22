use eggmail_storage::records::EncryptionKey;
use eggmail_storage::stores::config::ConfigStore;

use super::key_wrapping::{KeyWrapper, protection_of};
use crate::error::{Result, ServerError};
use crate::settings::secrets::KeyProtection;

pub struct RewrapPlan {
    pub unchanged: usize,
    pub changes: Vec<EncryptionKey>,
}

impl RewrapPlan {
    pub fn of(stored: &[EncryptionKey], target: &KeyWrapper, previous: Option<&KeyWrapper>) -> Result<Self> {
        let mut plan = Self { unchanged: 0, changes: Vec::new() };
        for key in stored {
            let used = protection_of(key);
            let is_unprotected = used == KeyProtection::None;
            if !is_unprotected && used != target.protection() {
                return Err(ServerError::new(format!(
                    "Encryption key {}: a key protected by '{}' cannot be converted to {}. Restore the configuration \
                     it was written under, or keep it.",
                    key.key_id,
                    key.wrapped_by,
                    target.protection().name()
                )));
            }

            let opened = if is_unprotected { KeyWrapper::Unprotected.unwrap(key) } else { target.unwrap(key) };
            let plain = match (opened, previous) {
                (Ok(_), _) if !is_unprotected => {
                    plan.unchanged += 1;
                    continue;
                }
                (Ok(plain), _) => plain,
                (Err(_), Some(previous)) => previous.unwrap(key).map_err(ServerError::new)?,
                (Err(problem), None) => {
                    return Err(ServerError::new(format!(
                        "{problem} To move the ring to the configured key, give the key it was protected with: \
                         --from-kms-key-file FILE."
                    )));
                }
            };
            plan.changes.push(EncryptionKey {
                wrapped_key: target.wrap(&plain)?,
                wrapped_by: target.label(),
                ..key.clone()
            });
        }

        Ok(plan)
    }

    pub async fn apply(&self, config: &ConfigStore) -> Result<()> {
        Ok(config.rewrap_encryption_keys(&self.changes).await?)
    }
}
