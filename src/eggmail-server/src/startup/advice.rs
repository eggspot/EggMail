use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_storage::StorageBackend;

use super::LOG_SOURCE;
use crate::settings::layers::{BOOTSTRAP_FILE_NAME, HOST_NAME_KEY, SettingLayer, SettingLayers, SettingSource};
use crate::settings::{LoadedSettings, Settings};

const NAME_OF_THE_CONTAINER: &str = "HOSTNAME";

pub fn has_chosen_host_name(layers: &SettingLayers) -> bool {
    layers.source_of(HOST_NAME_KEY).is_some_and(|layer| !is_set_by_the_container(layer))
}

fn is_set_by_the_container(layer: &SettingLayer) -> bool {
    layer.source() == SettingSource::Environment && layer.spelling_of(HOST_NAME_KEY) == Some(NAME_OF_THE_CONTAINER)
}

pub fn overridden_host_name(layers: &SettingLayers) -> Option<String> {
    let is_simple_variable = |layer: &SettingLayer| layer.source() == SettingSource::SimpleVariables;
    let used = layers.source_of(HOST_NAME_KEY).filter(|layer| is_simple_variable(layer))?.value(HOST_NAME_KEY)?;
    let others = layers.iter().filter(|layer| !is_simple_variable(layer) && !is_set_by_the_container(layer));
    let mut names = others.filter_map(|layer| layer.value(HOST_NAME_KEY)).map(|name| name.trim().trim_end_matches('.'));
    let different = names.find(|name| !name.is_empty() && !name.eq_ignore_ascii_case(used))?;
    Some(format!(
        "EGGMAIL_HOSTNAME ('{used}') overrides the different Hostname ('{different}') set in a file or the \
         environment. Remove one of them; only the command line (--Hostname=) is above EGGMAIL_HOSTNAME."
    ))
}

pub fn greeting_name_warnings(name: &str) -> Vec<String> {
    let mut warnings = Vec::new();
    if name.contains('_') {
        warnings.push(format!(
            "The host name '{name}' contains an underscore, which is not valid in a host name: many receiving servers \
             reject or score down a HELO name like that."
        ));
    }

    if !name.contains('.') {
        warnings.push(format!(
            "The host name '{name}' is a single label, not a fully qualified name: receiving servers expect a name \
             such as mail.example.com that resolves in DNS and matches the reverse DNS (PTR) of this server's IP \
             address."
        ));
    }

    warnings
}

pub fn unused_sqlite_data(settings: &Settings) -> Option<String> {
    let directory = &settings.storage.sqlite.data_directory;
    let is_forgotten = settings.storage.backend == StorageBackend::Postgres
        && directory.join("config.db").exists()
        && !directory.join(BOOTSTRAP_FILE_NAME).exists();
    is_forgotten.then(|| {
        format!(
            "PostgreSQL is selected (EGGMAIL_DATABASE / Storage:Backend) but '{}' holds the SQLite files of an earlier \
             run: the tenants, domains, keys and queued mail in them are NOT used by this start and this server begins \
             empty. To move them, stop this server, start the previous SQLite configuration and use the dashboard's \
             Storage switch, or `mta migrate-storage --to postgres` (docs/operations.md). To start fresh on purpose, \
             ignore this warning.",
            directory.display()
        )
    })
}

pub fn give(loaded: &LoadedSettings, log: &dyn MtaLog) {
    let LoadedSettings { settings, layers, .. } = loaded;
    let warn = |message: String| log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
    overridden_host_name(layers).into_iter().for_each(warn);
    if has_chosen_host_name(layers) {
        greeting_name_warnings(settings.greeting_name()).into_iter().for_each(warn);
    } else {
        warn(format!(
            "No host name is configured: using the machine name '{}' in SMTP greetings and certificates. Set \
             EGGMAIL_HOSTNAME to the DNS name of this server (for example mail.example.com), which also has to match \
             the reverse DNS (PTR) of its public IP address, or receiving servers will score your mail down.",
            settings.host_name
        ));
    }

    unused_sqlite_data(settings).into_iter().for_each(warn);
    if !settings.acme.enabled && settings.tls.certificate_path.is_none() {
        let message = "No ACME configured: the certificate stays self-signed until you set EGGMAIL_HOSTNAME and \
                       EGGMAIL_ACME_EMAIL or upload one in the dashboard.";
        log.write(LogLevel::Information, LOG_SOURCE, message, None);
    }
}
