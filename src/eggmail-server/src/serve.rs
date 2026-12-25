mod stop_request;
mod telemetry;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::log::{LogLevel, MtaLog};
use eggmail_core::message_trace::MessageTracer;
use eggmail_core::{Clock, SecretProtector, SystemClock};
use eggmail_observability::ConsoleLog;
use eggmail_storage::{Storage, StorageEnvironment};
use rustls::RootCertStore;
use tokio::time::timeout;

use self::telemetry::Telemetry;
use crate::commands::{
    Console, Exit, Outcome, Refusal, STOP_THE_SERVER, load_settings, offline_storage::own_data_directory,
};
use crate::domains::mta_sts_policy::MtaStsPolicy;
use crate::domains::names::usable_host_name;
use crate::domains::registration_at_start::register_listed_domains;
use crate::error::ServerError;
use crate::network::Network;
use crate::runtime::services::RunningServices;
use crate::runtime::{Runtime, RuntimeParts};
use crate::secrets::key_ring::{self, SecretKeyRing};
use crate::secrets::key_wrapping::{self, KeyWrapper};
use crate::settings::LoadedSettings;
use crate::settings::layers::SettingInputs;
use crate::settings::mail_clients::MailServers;
use crate::settings::secrets::{KeyProtection, SecretsSettings};
use crate::startup::data_directory::DataDirectoryLock;
use crate::startup::first_administrator::{self, FirstAdministrator};
use crate::startup::gate::{self, StartMode};
use crate::startup::{advice, relay_route, stored_layer};
use crate::trusted_roots;
use crate::web::dashboard::DashboardFiles;
use crate::web::policy_host::PolicyHost;
use crate::web::server::{WebLimits, WebServer, WebServerOptions};
use crate::web::trusted_proxies::TrustedProxies;
use crate::web::{SiteParts, site};

const TIME_TO_CLOSE_THE_WEB_SERVER: Duration = Duration::from_secs(20);
const TIME_TO_STOP: Duration = Duration::from_secs(45);
const LOG_SOURCE: &str = "startup";
const KEYS_ARE_UNPROTECTED: &str = "Secrets:KeyProtection is None: the key ring that encrypts the stored secrets is \
    itself stored unprotected. Use a certificate or an external key in production.";

pub(crate) async fn run(inputs: SettingInputs, console: &mut Console<'_>) -> Outcome {
    let loaded = load_settings(&inputs)?;
    let stop_requested = stop_request::listen()
        .map_err(|error| Refusal::failed(format!("The signals that stop the server cannot be received: {error}")))?;
    let clock: Arc<dyn Clock> = Arc::new(SystemClock);
    let console_log = Arc::new(ConsoleLog::to_standard_output(LogLevel::Information, Arc::clone(&clock)));
    let trusted_roots = trusted_roots::load(&*console_log);
    let telemetry = Telemetry::start(
        &loaded.settings.observability,
        &inputs.environment,
        &trusted_roots,
        Arc::clone(&clock),
        console_log,
    )?;
    let surroundings = Surroundings {
        clock,
        log: Arc::clone(&telemetry.log),
        tracer: telemetry.tracer.clone(),
        trusted_roots,
        network: None,
    };
    let outcome = match Server::start(&inputs, loaded, surroundings, console).await {
        Ok(mut server) => {
            telemetry.export_metrics(&server.runtime.metrics);
            let exit = tokio::select! {
                () = stop_requested => Exit::Success,
                problem = server.unexpected_end() => {
                    telemetry.log.write(LogLevel::Error, LOG_SOURCE, &problem, None);
                    Exit::Failed
                }
            };
            server.stop().await;
            Ok(exit)
        }
        Err(refusal) => Err(refusal),
    };
    telemetry.stop().await;
    outcome
}

pub struct Surroundings {
    pub clock: Arc<dyn Clock>,
    pub log: Arc<dyn MtaLog>,
    pub tracer: MessageTracer,
    pub trusted_roots: Arc<RootCertStore>,
    pub network: Option<Network>,
}

pub struct Server {
    pub runtime: Arc<Runtime>,
    services: RunningServices,
    web: WebServer,
    _lock: Option<DataDirectoryLock>,
}

impl Server {
    pub async fn start(
        inputs: &SettingInputs,
        loaded: LoadedSettings,
        surroundings: Surroundings,
        console: &mut Console<'_>,
    ) -> Outcome<Self> {
        let lock = own_data_directory(&loaded.settings.storage, STOP_THE_SERVER)?;
        let environment = StorageEnvironment {
            clock: Arc::clone(&surroundings.clock),
            log: Arc::clone(&surroundings.log),
            trusted_roots: Arc::clone(&surroundings.trusted_roots),
        };
        let storage = Storage::open(loaded.settings.storage.clone(), environment.clone()).await?;
        let (loaded, storage) = stored_layer::apply(inputs, loaded, storage, &environment).await?;
        let storage = Arc::new(storage);
        match Box::pin(start_on(Arc::clone(&storage), loaded, surroundings, console)).await {
            Ok((runtime, services, web)) => Ok(Self { runtime, services, web, _lock: lock }),
            Err(refusal) => {
                storage.close().await;
                Err(refusal)
            }
        }
    }

    pub fn web(&self) -> &WebServer {
        &self.web
    }

    pub fn services(&self) -> &RunningServices {
        &self.services
    }

    pub async fn unexpected_end(&mut self) -> String {
        self.services.unexpected_end().await
    }

    pub async fn stop(self) {
        let Self { runtime, services, web, _lock } = self;
        let finished = async { tokio::join!(web.stop(TIME_TO_CLOSE_THE_WEB_SERVER), services.stop()) };
        if timeout(TIME_TO_STOP, finished).await.is_err() {
            let message = format!("the server did not finish its work within {} s", TIME_TO_STOP.as_secs());
            runtime.parts.log.write(LogLevel::Warning, LOG_SOURCE, &message, None);
        }

        runtime.parts.storage.close().await;
    }
}

async fn start_on(
    storage: Arc<Storage>,
    loaded: LoadedSettings,
    surroundings: Surroundings,
    console: &mut Console<'_>,
) -> Outcome<(Arc<Runtime>, RunningServices, WebServer)> {
    let Surroundings { clock, log, tracer, trusted_roots, network } = surroundings;
    let start = gate::decide(&storage.transfer, &*clock, &*log).await?;
    let secrets = open_secrets(&loaded.settings.secrets, &storage, &*clock, &*log).await?;
    let network = match network {
        Some(network) => network,
        None => Network::of_settings(&loaded.settings, trusted_roots, Arc::clone(&clock))?,
    };
    let parts = RuntimeParts {
        settings: Arc::new(loaded),
        storage,
        clock,
        log,
        tracer,
        secrets,
        network,
        start_mode: start.mode,
    };
    let runtime = Arc::new(Runtime::build(parts).await?);
    apply_deployment(&runtime, console).await?;
    let web = open_web_server(&runtime)?;
    let services = RunningServices::start(Arc::clone(&runtime)).await?;
    Ok((runtime, services, web))
}

pub(crate) async fn open_secrets(
    settings: &SecretsSettings,
    storage: &Storage,
    clock: &dyn Clock,
    log: &dyn MtaLog,
) -> Outcome<Arc<dyn SecretProtector>> {
    let wrapper = KeyWrapper::of_settings(settings).map_err(|problem| Refusal::bad_settings([problem]))?;
    let ring = SecretKeyRing::open(&storage.config, &wrapper, clock).await.map_err(refusal_of)?;
    let stored = storage.config.encryption_keys().await?;
    let unprotected = (settings.key_protection == KeyProtection::None).then(|| KEYS_ARE_UNPROTECTED.to_owned());
    let warnings = key_wrapping::warnings(settings)
        .into_iter()
        .chain(key_ring::warning(settings.key_protection, &stored))
        .chain(unprotected);
    for warning in warnings {
        log.write(LogLevel::Warning, LOG_SOURCE, &warning, None);
    }

    Ok(Arc::new(ring))
}

async fn apply_deployment(runtime: &Runtime, console: &mut Console<'_>) -> Outcome<()> {
    let RuntimeParts { settings: loaded, storage, clock, log, secrets, start_mode, .. } = &runtime.parts;
    let settings = &loaded.settings;
    let administrator = &settings.first_administrator;
    let created = first_administrator::ensure(administrator, &storage.config, &**clock, &**log).await;
    if let FirstAdministrator::CreatedWithPassword(password) = created.map_err(refusal_of)? {
        let https_port = settings.dashboard.https_port;
        first_administrator::write_notice(console.output, administrator.user_name.trim(), &password, https_port)
            .map_err(|error| Refusal::failed(format!("The one-time password could not be shown: {error}")))?;
    }

    if *start_mode == StartMode::Normal {
        let applied = relay_route::apply(&settings.delivery.relay, &storage.config, &**secrets, &**log).await;
        applied.map_err(refusal_of)?;
        register_listed_domains(
            &settings.domains.registered_at_start,
            settings.api.max_domains_per_tenant,
            runtime.verification.registrar(),
            &**log,
        )
        .await?;
    }

    advice::give(loaded, &**log);
    Ok(())
}

fn refusal_of(error: ServerError) -> Refusal {
    if error.storage_error().is_some() { error.into() } else { Refusal::bad_settings([error]) }
}

fn open_web_server(runtime: &Runtime) -> Outcome<WebServer> {
    let RuntimeParts { clock, log, storage, .. } = &runtime.parts;
    let settings = runtime.parts.settings();
    let host_name = usable_host_name(&settings.host_name);
    let policy = MtaStsPolicy::of_settings(&settings.domains, host_name.as_deref());
    let policy_host =
        policy.map(|policy| PolicyHost::new(&policy, storage.config.clone(), Arc::clone(clock), Arc::clone(log)));
    let dashboard = DashboardFiles::directory_of_this_server()
        .and_then(|directory| DashboardFiles::load(&directory))
        .map_err(|error| Refusal::failed(format!("The files of the dashboard cannot be read: {error}")))?;
    let api = Arc::clone(&runtime.api).router();
    let mail_servers = MailServers::of_settings(settings);
    let origin = settings.dashboard.public_origin();
    let site = site(SiteParts { api, dashboard, policy_host, mail_servers, origin, clock: Arc::clone(clock) });
    let dashboard = &settings.dashboard;
    let at_port = |port| SocketAddr::new(dashboard.bind_address, port);
    let options = WebServerOptions {
        http: at_port(dashboard.http_port),
        https: dashboard.https_enabled.then(|| at_port(dashboard.https_port)),
        admin_keys: settings.api.admin_key_port.map(at_port),
        trusted_proxies: TrustedProxies::new(dashboard.trusted_proxies.clone()),
        limits: WebLimits::default(),
    };
    let certificates = Arc::clone(&runtime.certificates);
    let web = WebServer::start(&options, site, certificates, Arc::clone(log)).map_err(ServerError::of)?;
    let places = [
        Some(format!("dashboard and API on http://{}", web.http_address())),
        web.https_address().map(|address| format!("dashboard and API on https://{address}")),
        web.admin_key_address().map(|address| format!("API for admin keys on http://{address}")),
    ];
    for place in places.into_iter().flatten() {
        log.write(LogLevel::Information, "http", &place, None);
    }

    Ok(web)
}
