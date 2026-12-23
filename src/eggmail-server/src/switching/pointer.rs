use std::path::PathBuf;

use eggmail_storage::options::PostgresOptions;
use eggmail_storage::{StorageBackend, StorageOptions};
use eggmail_storage_portability::effective_settings::{self, HISTORY_MODE};
use eggmail_storage_portability::{Activation, ActivationRequest, Result, SwitchActivator};
use uuid::Uuid;

use super::cutover_patch::CutoverPatch;
use super::pointer_file::PointerFile;
use super::target;
use crate::settings::layers::{DATA_DIRECTORY_KEY, SettingLayers, SettingSource};

pub const BACKEND_KEY: &str = "Storage:Backend";
pub const RUNTIME_CONNECTION_KEY: &str = "Storage:Postgres:RuntimeConnectionString";
pub const OWNER_CONNECTION_KEY: &str = "Storage:Postgres:OwnerConnectionString";
pub const READ_ONLY_CONNECTION_KEY: &str = "Storage:Postgres:ReadOnlyConnectionString";
pub(super) const INLINE_KEY: &str = "Secrets:KmsKey";

#[derive(Clone)]
pub struct PointerSetting {
    pub key: String,
    pub value: String,
    pub is_secret: bool,
}

impl PointerSetting {
    fn plain(key: &str, value: impl Into<String>) -> Self {
        Self { key: key.to_owned(), value: value.into(), is_secret: false }
    }

    fn secret(key: &str, value: &str) -> Self {
        Self { key: key.to_owned(), value: value.to_owned(), is_secret: true }
    }
}

pub struct StoragePointer {
    layers: SettingLayers,
    file: PointerFile,
}

impl StoragePointer {
    pub fn new(layers: SettingLayers, bootstrap_file: PathBuf) -> Self {
        Self { layers, file: PointerFile::new(bootstrap_file) }
    }

    pub fn is_held_by_deployment(&self, target: &StorageOptions) -> bool {
        self.settings_for(target).iter().any(|setting| self.supplier_of(&setting.key).is_some())
    }

    fn settings_for(&self, target: &StorageOptions) -> Vec<PointerSetting> {
        let mut settings = settings_of_storage(target);
        let mode = target.history.mode.name();
        let moves_with_the_data =
            self.stored(HISTORY_MODE).is_some_and(|stored| stored.trim().eq_ignore_ascii_case(mode));
        if !moves_with_the_data {
            settings.push(PointerSetting::plain(HISTORY_MODE, mode));
        }

        for (key, value) in target::secret_settings_of_target(&self.layers) {
            let is_secret = key.eq_ignore_ascii_case(INLINE_KEY);
            settings.push(PointerSetting { key, value, is_secret });
        }

        settings
    }

    fn carried_from(&self, source: &StorageOptions) -> Vec<PointerSetting> {
        let differences = effective_settings::differences(&StorageOptions::default(), source).into_iter();
        let carried = differences.filter(|setting| setting.key != HISTORY_MODE && self.stored(setting.key).is_none());
        carried.map(|setting| PointerSetting::plain(setting.key, setting.to)).collect()
    }

    fn stored(&self, key: &str) -> Option<&str> {
        self.layers.source_of(key).filter(|layer| layer.source() == SettingSource::StoredSettings)?.value(key)
    }

    fn supplier_of(&self, key: &str) -> Option<SettingSource> {
        let of_the_deployment =
            self.layers.iter().rev().filter(|layer| {
                !matches!(layer.source(), SettingSource::BootstrapFile | SettingSource::StoredSettings)
            });
        of_the_deployment.filter(|layer| layer.value(key).is_some()).map(|layer| layer.source()).next()
    }
}

impl SwitchActivator for StoragePointer {
    fn activate(&self, request: ActivationRequest<'_>) -> Result<Activation> {
        let pointer = self.settings_for(request.target);
        let carried = self.carried_from(request.source);
        let suppliers: Vec<(&str, &str)> = pointer
            .iter()
            .filter_map(|setting| Some((setting.key.as_str(), self.supplier_of(&setting.key)?.describe())))
            .collect();
        if suppliers.is_empty() {
            self.file.write(request.switch_id, pointer.iter().chain(&carried))?;
            let summary = format!(
                "The bootstrap file {} now points at the {} target (the previous file is kept for rollback). Restart \
                 the application; the target becomes Active when it starts.",
                self.file.path().display(),
                request.target.backend.name()
            );
            return Ok(Activation::BootstrapFileWritten { file: self.file.path().to_path_buf(), summary });
        }

        let held: Vec<String> = suppliers.iter().map(|(key, supplier)| format!("{key} by {supplier}")).collect();
        let summary = format!(
            "The storage pointer is supplied by the deployment ({}), so EggMail does not rewrite it. Apply the patch \
             below and restart; the target becomes Active when it starts.",
            held.join(", ")
        );
        let patch = CutoverPatch {
            switch_id: request.switch_id,
            pointer: &pointer,
            carried: &carried,
            suppliers: &suppliers,
            current: &self.layers,
        };
        Ok(Activation::CutoverPatch { patch: patch.to_string(), summary })
    }

    fn restore(&self, switch_id: Uuid) -> Result<()> {
        self.file.restore(switch_id)
    }

    fn forget(&self, switch_id: Uuid) -> Result<()> {
        self.file.forget(switch_id)
    }
}

fn settings_of_storage(target: &StorageOptions) -> Vec<PointerSetting> {
    let mut settings = vec![PointerSetting::plain(BACKEND_KEY, target.backend.name())];
    match target.backend {
        StorageBackend::Postgres => settings.extend(settings_of_postgres(&target.postgres)),
        StorageBackend::Sqlite => settings.extend(settings_of_sqlite(target)),
    }

    settings
}

fn settings_of_postgres(postgres: &PostgresOptions) -> Vec<PointerSetting> {
    let default = PostgresOptions::default();
    let connections = [
        (RUNTIME_CONNECTION_KEY, &postgres.runtime_connection_string),
        (OWNER_CONNECTION_KEY, &postgres.owner_connection_string),
        (READ_ONLY_CONNECTION_KEY, &postgres.read_only_connection_string),
    ];
    let given = connections.into_iter().filter_map(|(key, text)| Some(PointerSetting::secret(key, text.as_deref()?)));
    let mut settings: Vec<_> = given.collect();
    let read_only_timeout = postgres.read_only_statement_timeout;
    if postgres.read_only_connection_string.is_some() && read_only_timeout != default.read_only_statement_timeout {
        let seconds = read_only_timeout.as_secs().to_string();
        settings.push(PointerSetting::plain("Storage:Postgres:ReadOnlyStatementTimeoutSeconds", seconds));
    }

    if !postgres.auto_migrate {
        settings.push(PointerSetting::plain("Mail:Database:Migrate", "Never"));
    }

    if postgres.max_pool_size != default.max_pool_size {
        let connections = postgres.max_pool_size.to_string();
        settings.push(PointerSetting::plain("Storage:Postgres:MaxPoolSize", connections));
    }

    settings
}

fn settings_of_sqlite(target: &StorageOptions) -> Vec<PointerSetting> {
    let (sqlite, default) = (&target.sqlite, StorageOptions::default().sqlite);
    let directory = std::path::absolute(&sqlite.data_directory).unwrap_or_else(|_| sqlite.data_directory.clone());
    let choices = [
        ("Sqlite:SyncMode", sqlite.sync_mode.name(), default.sync_mode.name()),
        ("Sqlite:ConfigSyncMode", sqlite.config_sync_mode.name(), default.config_sync_mode.name()),
        ("Sqlite:QueuePersistence", sqlite.queue_persistence.name(), default.queue_persistence.name()),
    ];
    let chosen = choices.into_iter().filter(|(_, value, default)| value != default);
    [PointerSetting::plain(DATA_DIRECTORY_KEY, directory.to_string_lossy())]
        .into_iter()
        .chain(chosen.map(|(key, value, _)| PointerSetting::plain(key, value)))
        .collect()
}
