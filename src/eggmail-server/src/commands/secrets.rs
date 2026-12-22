use std::path::Path;

use eggmail_storage::stores::config::ConfigStore;

use super::offline_storage::OfflineStorage;
use super::options::{take_flag, take_value, take_word};
use super::{Console, Exit, Outcome, Refusal, STOP_THE_SERVER, load_settings};
use crate::secrets::key_wrapping::{KeyWrapper, LocalKey};
use crate::secrets::rewrap::RewrapPlan;
use crate::settings::layers::SettingInputs;
use crate::settings::secrets::{KeyProtection, SecretsSettings};

const USAGE: &str = "Usage: mta secrets rewrap [--apply] [--from-kms-key-file FILE | --from-kms-key VALUE] (plus any \
                     configuration option, for example --Sqlite:DataDirectory=/data)";

pub async fn run(mut inputs: SettingInputs, console: &mut Console<'_>) -> Outcome {
    let arguments = &mut inputs.arguments;
    if take_word(arguments, &["rewrap"]).is_none() {
        return Err(Refusal::usage(USAGE));
    }

    let applies = take_flag(arguments, "--apply");
    let previous_file = take_value(arguments, "--from-kms-key-file");
    let previous_text = take_value(arguments, "--from-kms-key");
    let loaded = load_settings(&inputs)?;
    if loaded.settings.secrets.key_protection == KeyProtection::None {
        return Err(Refusal::usage(
            "Secrets:KeyProtection is None: there is nothing to protect the ring with. Set Secrets:KeyProtection=Kms \
             (or Certificate) first.",
        ));
    }

    let previous = match (&previous_file, &previous_text) {
        (None, None) => None,
        (file, text) => {
            let key = LocalKey::read(file.as_deref().map(Path::new), text.as_deref()).map_err(Refusal::usage)?;
            Some(KeyWrapper::LocalKey(key))
        }
    };
    let opened = OfflineStorage::open(loaded, STOP_THE_SERVER).await?;
    let settings = &opened.loaded.settings.secrets;
    let outcome = rewrap(&opened.storage.config, settings, previous.as_ref(), applies, console).await;
    opened.storage.close().await;
    outcome
}

async fn rewrap(
    config: &ConfigStore,
    settings: &SecretsSettings,
    previous: Option<&KeyWrapper>,
    applies: bool,
    console: &mut Console<'_>,
) -> Outcome {
    let target = KeyWrapper::of_settings(settings).map_err(Refusal::usage)?;
    let stored = config.encryption_keys().await?;
    let plan = RewrapPlan::of(&stored, &target, previous)?;
    let (total, unchanged, changed) = (stored.len(), plan.unchanged, plan.changes.len());
    console.say(format_args!(
        "{total} key(s) in the ring: {unchanged} already protected as configured, {changed} to rewrap."
    ));
    if changed == 0 {
        return Ok(Exit::Success);
    }

    if !applies {
        console.say("Nothing was changed. Back up the database, stop the server, and run again with --apply.");
        return Ok(Exit::Success);
    }

    plan.apply(config).await?;
    let protection = settings.key_protection.name();
    console.say(format_args!("Rewrapped {changed} key(s) under Secrets:KeyProtection={protection}."));
    Ok(Exit::Success)
}
