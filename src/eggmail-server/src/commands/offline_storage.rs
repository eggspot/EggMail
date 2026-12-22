use eggmail_core::NullLog;
use eggmail_storage::{Storage, StorageBackend, StorageEnvironment, StorageOptions};

use super::{Exit, Outcome, Refusal};
use crate::settings::LoadedSettings;
use crate::settings::layers::SettingInputs;
use crate::startup::data_directory::{DataDirectoryLock, problem_of};
use crate::startup::stored_layer;
use crate::trusted_roots;

pub(crate) struct OfflineStorage {
    pub(crate) loaded: LoadedSettings,
    pub(crate) storage: Storage,
    environment: StorageEnvironment,
    _lock: Option<DataDirectoryLock>,
}

impl OfflineStorage {
    pub(crate) async fn open(loaded: LoadedSettings, when_in_use: &str) -> Outcome<Self> {
        let options = loaded.settings.storage.clone();
        let lock = own_data_directory(&options, when_in_use)?;
        let environment =
            StorageEnvironment { trusted_roots: trusted_roots::load(&NullLog), ..StorageEnvironment::default() };
        let storage = Storage::open(options, environment.clone()).await?;
        Ok(Self { loaded, storage, environment, _lock: lock })
    }

    pub(crate) async fn with_stored_settings(self, inputs: &SettingInputs) -> Outcome<Self> {
        let (loaded, storage) = stored_layer::apply(inputs, self.loaded, self.storage, &self.environment).await?;
        Ok(Self { loaded, storage, ..self })
    }
}

pub(crate) fn own_data_directory(options: &StorageOptions, when_in_use: &str) -> Outcome<Option<DataDirectoryLock>> {
    let directory = &options.sqlite.data_directory;
    if options.backend == StorageBackend::Sqlite
        && let Some(problem) = problem_of(directory)
    {
        return Err(Refusal::bad_settings([problem]));
    }

    DataDirectoryLock::for_storage(options)
        .map_err(|error| Refusal { exit: Exit::DirectoryInUse, message: format!("{error} {when_in_use}") })
}
