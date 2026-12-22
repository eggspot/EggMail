use eggmail_core::log::LogLevel;
use eggmail_storage::{Storage, StorageEnvironment};

use super::LOG_SOURCE;
use crate::error::Result;
use crate::settings::LoadedSettings;
use crate::settings::layers::SettingInputs;
use crate::settings::stored::stored_settings;

pub async fn apply(
    inputs: &SettingInputs,
    deployed: LoadedSettings,
    storage: Storage,
    environment: &StorageEnvironment,
) -> Result<(LoadedSettings, Storage)> {
    let stored_settings = stored_settings(&storage.config).await?;
    if stored_settings.is_empty() {
        return Ok((deployed, storage));
    }

    let merged = LoadedSettings::load(&SettingInputs { stored_settings, ..inputs.clone() });
    if !merged.is_valid() {
        for problem in &merged.problems {
            let message = format!("ignoring stored settings: {problem}");
            environment.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
        }

        return Ok((deployed, storage));
    }

    if merged.settings.storage == deployed.settings.storage {
        return Ok((merged, storage));
    }

    let message = "stored settings change the storage options; reopening the storage";
    environment.log.write(LogLevel::Information, LOG_SOURCE, message, None);
    storage.close().await;
    let reopened = Storage::open(merged.settings.storage.clone(), environment.clone()).await?;
    Ok((merged, reopened))
}
