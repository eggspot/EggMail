mod arguments;
mod steps;

use std::mem;
use std::sync::Arc;

use eggmail_core::NullLog;
use eggmail_storage::{Storage, StorageEnvironment};
use eggmail_storage_portability::{
    ChunkLimits, EngineServices, ErrorKind, OfflineHost, PortabilityError, SwitchEngine,
};

use self::arguments::{Arguments, Request, USAGE};
use self::steps::{StepRun, describe_preflight};
use super::offline_storage::own_data_directory;
use super::{Console, Exit, Outcome, Refusal, STOP_THE_SERVER, load_settings};
use crate::settings::layers::{BootstrapFile, DATA_DIRECTORY_KEY, SettingInputs};
use crate::settings::{LoadedSettings, Settings};
use crate::startup::stored_layer;
use crate::switching::pointer::StoragePointer;
use crate::switching::pointer_file::PointerFile;
use crate::switching::store::SwitchStore;
use crate::switching::target::settings_of_target;
use crate::trusted_roots;

pub async fn run(mut inputs: SettingInputs, console: &mut Console<'_>) -> Outcome {
    let mut arguments = match Request::parse(mem::take(&mut inputs.arguments)) {
        Ok(Request::Run(arguments)) => *arguments,
        Ok(Request::Help) => {
            console.say(USAGE);
            return Ok(Exit::Success);
        }
        Err(problem) => {
            return Err(Refusal::usage(format!("{problem}\nRun 'mta migrate-storage --help' for usage.")));
        }
    };
    inputs.arguments = mem::take(&mut arguments.settings);
    let passphrase = arguments.passphrase(&inputs.environment).map_err(Refusal::usage)?;
    if let Some(file) = &arguments.bootstrap_file {
        inputs.bootstrap_file = BootstrapFile::At(file.clone());
    }

    let bootstrap_file = arguments.bootstrap_file.clone().unwrap_or_else(|| inputs.bootstrap_path());
    if arguments.step.concerns_the_source_after_activation()
        && let Some(former) = PointerFile::new(bootstrap_file.clone()).before_activation()
    {
        inputs.bootstrap_file = former;
    }

    let loaded = load_settings(&inputs)?;
    let stores = Stores::open(&arguments, &inputs, loaded).await?;
    let engine = stores.engine(StoragePointer::new(stores.settings.layers.clone(), bootstrap_file));
    let quiesce_timeout = stores.settings.settings.switch.quiesce_timeout;
    let step = StepRun { arguments: &arguments, engine: &engine, passphrase, quiesce_timeout, console };
    let outcome = tokio::select! {
        outcome = step.run() => Some(outcome),
        Ok(()) = tokio::signal::ctrl_c() => None,
    };
    stores.close().await;
    match outcome {
        Some(Ok(exit)) => Ok(exit),
        Some(Err(error)) => Err(refusal(&error, console)),
        None => Err(cancelled()),
    }
}

struct Stores {
    settings: LoadedSettings,
    source: Option<SwitchStore>,
    target: Option<SwitchStore>,
    environment: StorageEnvironment,
}

impl Stores {
    async fn open(arguments: &Arguments, inputs: &SettingInputs, configured: LoadedSettings) -> Outcome<Self> {
        let environment =
            StorageEnvironment { trusted_roots: trusted_roots::load(&NullLog), ..StorageEnvironment::default() };
        let described = described_target(arguments, &configured)?;
        if arguments.step.concerns_only_the_target() {
            let settings = described.unwrap_or(configured);
            let target = Some(open_store(&settings.settings, &environment).await?);
            return Ok(Self { settings, source: None, target, environment });
        }

        let (settings, source) = open_source(inputs, configured, &environment).await?;
        let target = async {
            match described_target(arguments, &settings)? {
                Some(described) => open_store(&described.settings, &environment).await.map(Some),
                None => Ok(None),
            }
        };
        match target.await {
            Ok(target) => Ok(Self { settings, source: Some(source), target, environment }),
            Err(refusal) => {
                source.close().await;
                Err(refusal)
            }
        }
    }

    fn engine(&self, pointer: StoragePointer) -> SwitchEngine {
        let StorageEnvironment { clock, log, .. } = self.environment.clone();
        let services = EngineServices {
            host: Arc::new(OfflineHost),
            activator: Some(Arc::new(pointer)),
            clock,
            log,
            chunk_limits: ChunkLimits::default(),
        };
        let endpoint_of = |store: &Option<SwitchStore>| store.as_ref().map(SwitchStore::endpoint);
        SwitchEngine::new(endpoint_of(&self.source), endpoint_of(&self.target), services)
    }

    async fn close(&self) {
        for store in [&self.target, &self.source].into_iter().flatten() {
            store.close().await;
        }
    }
}

fn described_target(arguments: &Arguments, configured: &LoadedSettings) -> Outcome<Option<LoadedSettings>> {
    let Some(backend) = arguments.to else {
        return Ok(None);
    };
    let directory = arguments.target_directory.iter().map(|path| (DATA_DIRECTORY_KEY.to_owned(), path.clone()));
    let described = settings_of_target(&configured.layers, backend, directory.collect());
    if described.is_valid() {
        return Ok(Some(described));
    }

    let problems: Vec<_> =
        described.problems.iter().map(|problem| format!("target configuration error: {problem}")).collect();
    Err(Refusal { exit: Exit::BadSettings, message: problems.join("\n") })
}

async fn open_store(settings: &Settings, environment: &StorageEnvironment) -> Outcome<SwitchStore> {
    let lock = own_data_directory(&settings.storage, STOP_THE_SERVER)?;
    Ok(SwitchStore::open(settings, lock, environment.clone()).await?)
}

async fn open_source(
    inputs: &SettingInputs,
    configured: LoadedSettings,
    environment: &StorageEnvironment,
) -> Outcome<(LoadedSettings, SwitchStore)> {
    let options = configured.settings.storage.clone();
    let lock = own_data_directory(&options, STOP_THE_SERVER)?;
    let storage = Storage::open(options, environment.clone()).await?;
    let (settings, storage) = stored_layer::apply(inputs, configured, storage, environment).await?;
    let store = SwitchStore::of_storage(storage, &settings.settings.secrets, lock, &*environment.clock).await?;
    Ok((settings, store))
}

fn refusal(error: &PortabilityError, console: &mut Console<'_>) -> Refusal {
    if let Some(report) = error.preflight() {
        console.say(describe_preflight(report));
    }

    match error.kind() {
        ErrorKind::Refused => Refusal { exit: Exit::Refused, message: format!("refused: {error}") },
        ErrorKind::DamagedBundle => {
            Refusal { exit: Exit::DamagedBundle, message: format!("bundle problem: {error}") }
        }
        ErrorKind::Cancelled => cancelled(),
        ErrorKind::Failed => Refusal::failed(error.to_string()),
    }
}

fn cancelled() -> Refusal {
    Refusal { exit: Exit::Cancelled, message: "cancelled; run the command again to resume.".to_owned() }
}
