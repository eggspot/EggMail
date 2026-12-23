use eggmail_core::clock::Clock;
use eggmail_core::ids;
use eggmail_objects::{Bucket, ObjectStorageError};
use eggmail_storage::records::Setting;
use eggmail_storage::stores::config::ConfigStore;
use serde_json::{Value, json};

use crate::creation_lease::find_or_create;
use crate::error::Result;
use crate::settings::stored::scalar;

pub const INSTALLATION_SETTING: &str = "object_storage.installation_id";
const MARKER_NAME: &str = "eggmail-installation.json";
const LEASE_NAME: &str = "object-storage-installation";
const MAX_MARKER_BYTES: usize = 4096;
const FIELD: &str = "installationId";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BucketOwner {
    ThisInstallation,
    AnotherInstallation,
}

pub(super) async fn installation_id(config: &ConfigStore, clock: &dyn Clock) -> Result<String> {
    let find = async || {
        let settings = config.settings(None).await?;
        let stored = settings.iter().find(|one| one.key == INSTALLATION_SETTING && one.tenant_id.is_none());
        Ok(stored.and_then(|setting| scalar(&setting.value_json)))
    };
    let create = async || {
        let id = ids::compact(ids::new_id());
        let setting = Setting {
            key: INSTALLATION_SETTING.to_owned(),
            tenant_id: None,
            value_json: Value::String(id.clone()).to_string(),
            updated_at: clock.now(),
        };
        config.set_setting(&setting).await?;
        Ok(id)
    };
    find_or_create(config, clock, LEASE_NAME, find, create).await
}

pub(super) async fn owner_of(
    bucket: &Bucket,
    prefix: &str,
    installation_id: &str,
) -> Result<BucketOwner, ObjectStorageError> {
    let key = format!("{prefix}{MARKER_NAME}");
    if let Some(marker) = bucket.get(&key, MAX_MARKER_BYTES).await? {
        return Ok(owner_in(&marker, installation_id));
    }

    bucket.put(&key, json!({ FIELD: installation_id }).to_string().into()).await?;
    let marker = bucket.get(&key, MAX_MARKER_BYTES).await?.ok_or(ObjectStorageError::UnreadableAnswer)?;
    Ok(owner_in(&marker, installation_id))
}

fn owner_in(marker: &[u8], installation_id: &str) -> BucketOwner {
    let marker: Option<Value> = serde_json::from_slice(marker).ok();
    let is_ours = marker.is_some_and(|marker| marker[FIELD] == installation_id);
    if is_ours { BucketOwner::ThisInstallation } else { BucketOwner::AnotherInstallation }
}
