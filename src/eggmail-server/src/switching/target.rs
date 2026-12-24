use eggmail_storage::StorageBackend;
use eggmail_storage::connection_string::ConnectionString;

use super::pointer::{BACKEND_KEY, OWNER_CONNECTION_KEY, READ_ONLY_CONNECTION_KEY, RUNTIME_CONNECTION_KEY};
use crate::settings::LoadedSettings;
use crate::settings::layers::{DATA_DIRECTORY_KEY, SettingLayer, SettingLayers, SettingSource, key_below};
use crate::storage_switch::{SwitchError, SwitchResult, SwitchTarget};

const TARGET_SECTION: &str = "SwitchTarget";
const SOURCE_SECTION: &str = "SwitchSource";
const CONNECTIONS: &str = "Connections";
const SECRETS: &str = "Secrets";
const OTHER_OBJECT_STORAGE: &str = "A switch does not copy message bodies out of the object storage: remove \
                                    SwitchTarget:ObjectStorage:Endpoint, Bucket and Prefix so both sides use the \
                                    same bucket and prefix.";

pub fn backend_of_name(name: &str) -> Option<StorageBackend> {
    match name.to_ascii_lowercase().as_str() {
        "postgres" | "postgresql" => Some(StorageBackend::Postgres),
        "sqlite" => Some(StorageBackend::Sqlite),
        _ => None,
    }
}

pub fn settings_of_target(
    layers: &SettingLayers,
    backend: StorageBackend,
    changes: Vec<(String, String)>,
) -> LoadedSettings {
    let mut target = described_in(TARGET_SECTION, layers, backend, changes);
    let source = LoadedSettings::of_layers(layers.clone());
    if !source.settings.object_storage.keeps_objects_where(&target.settings.object_storage) {
        target.problems.push(OTHER_OBJECT_STORAGE.to_owned());
    }

    target
}

pub fn settings_of_former_source(layers: &SettingLayers, backend: StorageBackend) -> Option<LoadedSettings> {
    let is_described = !layers.section(SOURCE_SECTION).is_empty();
    is_described.then(|| described_in(SOURCE_SECTION, layers, backend, Vec::new()))
}

pub fn secret_settings_of_target(layers: &SettingLayers) -> Vec<(String, String)> {
    let mut settings = layers.section(TARGET_SECTION);
    settings.retain(|(key, _)| key_below(key, SECRETS).is_some());
    settings
}

pub fn settings_of_request(layers: &SettingLayers, target: &SwitchTarget) -> SwitchResult<LoadedSettings> {
    let loaded = match target {
        SwitchTarget::Sqlite { directory } => {
            let directory = (DATA_DIRECTORY_KEY.to_owned(), directory.clone());
            settings_of_target(layers, StorageBackend::Sqlite, vec![directory])
        }
        SwitchTarget::PostgresConnection { name } => {
            let key = format!("{TARGET_SECTION}:{CONNECTIONS}:{name}");
            let connection = layers.value(&key).ok_or_else(|| SwitchError::Invalid {
                field: Some("target.connectionName"),
                problem: format!("No connection named '{name}' is configured ({key})."),
            })?;
            let connection = (RUNTIME_CONNECTION_KEY.to_owned(), connection.to_owned());
            settings_of_target(layers, StorageBackend::Postgres, vec![connection])
        }
        SwitchTarget::Postgres { host, port, database } => {
            let connections = connections_on(layers, host, *port, database)?;
            settings_of_target(layers, StorageBackend::Postgres, connections)
        }
    };
    if loaded.is_valid() {
        return Ok(loaded);
    }

    let problems = loaded.problems.join(" ");
    Err(invalid_target(format!("The target configuration is invalid: {problems}")))
}

fn connections_on(
    layers: &SettingLayers,
    host: &str,
    port: Option<u16>,
    database: &str,
) -> SwitchResult<Vec<(String, String)>> {
    let described = settings_of_target(layers, StorageBackend::Postgres, Vec::new()).layers;
    let mut connections = Vec::new();
    for key in [RUNTIME_CONNECTION_KEY, OWNER_CONNECTION_KEY, READ_ONLY_CONNECTION_KEY] {
        let text = match described.value(key) {
            Some(text) => text,
            None if key == RUNTIME_CONNECTION_KEY => "",
            None => continue,
        };
        let connection = ConnectionString::parse(text)
            .map_err(|_| invalid_target(format!("{TARGET_SECTION}:{key} is not a valid connection string.")))?;
        connections.push((key.to_owned(), connection.on_server(host, port, database)));
    }

    Ok(connections)
}

fn invalid_target(problem: String) -> SwitchError {
    SwitchError::Invalid { field: Some("target"), problem }
}

fn described_in(
    section: &str,
    layers: &SettingLayers,
    backend: StorageBackend,
    changes: Vec<(String, String)>,
) -> LoadedSettings {
    let described = layers.section(section).into_iter().filter(|(key, _)| key_below(key, CONNECTIONS).is_none());
    let backend = (BACKEND_KEY.to_owned(), backend.name().to_owned());
    let values = described.chain([backend]).chain(changes);
    LoadedSettings::of_layers(layers.clone().with_layer(SettingLayer::new(SettingSource::CommandLine, values)))
}
