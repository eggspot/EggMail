pub mod admin;
pub(crate) mod agent_server;
pub mod connect;
pub mod disconnect;
pub mod domains;
pub mod mail;
pub mod mcp;
pub mod migrate_storage;
pub(crate) mod offline_storage;
mod options;
pub mod secrets;

use std::fmt::Display;
use std::io::Write;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::clock::SystemClock;
use eggmail_core::log::LogLevel;
use eggmail_gateway::client::GatewayError;
use eggmail_http_client::{Bytes, HeaderMap, HttpClient, HttpClientOptions, HttpRequest, Method, Reach, Url};
use eggmail_mcp::remote::RemoteError;
use eggmail_observability::ConsoleLog;
use eggmail_storage::{Storage, StorageEnvironment, StorageError};
use rustls::RootCertStore;

use crate::error::ServerError;
use crate::settings::LoadedSettings;
use crate::settings::dashboard::DashboardSettings;
use crate::settings::layers::SettingInputs;
use crate::{serve, trusted_roots};

const COMMANDS: &str = "serve (default), connect, disconnect, migrate-db, migrate-storage, admin, domains, secrets, mail, mcp, \
     --healthcheck, --version";
const HEALTH_CHECK_TIMEOUT: Duration = Duration::from_secs(4);
pub(crate) const STOP_THE_SERVER: &str = "Stop the server first.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    Success = 0,
    Failed = 1,
    BadSettings = 2,
    NotReady = 3,
    Refused = 4,
    DamagedBundle = 5,
    Usage = 64,
    Cancelled = 130,
}

impl From<Exit> for ExitCode {
    fn from(exit: Exit) -> Self {
        Self::from(exit as u8)
    }
}

pub struct Console<'a> {
    pub output: &'a mut (dyn Write + Send),
    pub error: &'a mut (dyn Write + Send),
}

impl Console<'_> {
    pub(crate) fn say(&mut self, text: impl Display) {
        let _ = writeln!(self.output, "{text}");
    }

    fn complain(&mut self, text: impl Display) {
        let _ = writeln!(self.error, "{text}");
    }
}

#[derive(Debug)]
pub struct Refusal {
    pub exit: Exit,
    pub message: String,
}

impl Refusal {
    pub(crate) fn failed(message: impl Into<String>) -> Self {
        Self { exit: Exit::Failed, message: message.into() }
    }

    pub(crate) fn usage(message: impl Into<String>) -> Self {
        Self { exit: Exit::Usage, message: message.into() }
    }

    pub(crate) fn bad_settings<P: Display>(problems: impl IntoIterator<Item = P>) -> Self {
        let lines: Vec<_> = problems.into_iter().map(|problem| format!("configuration error: {problem}")).collect();
        Self { exit: Exit::BadSettings, message: lines.join("\n") }
    }
}

impl From<ServerError> for Refusal {
    fn from(error: ServerError) -> Self {
        Self::failed(error.to_string())
    }
}

impl From<StorageError> for Refusal {
    fn from(error: StorageError) -> Self {
        Self::failed(error.to_string())
    }
}

impl From<RemoteError> for Refusal {
    fn from(error: RemoteError) -> Self {
        let exit = match error {
            RemoteError::InvalidServer | RemoteError::InvalidKey => Exit::Usage,
            RemoteError::KeyRefused => Exit::Refused,
            _ => Exit::Failed,
        };
        Self { exit, message: error.to_string() }
    }
}

impl From<GatewayError> for Refusal {
    fn from(error: GatewayError) -> Self {
        let exit = match error {
            GatewayError::InvalidServer => Exit::Usage,
            GatewayError::SecretRefused | GatewayError::Refused(_) => Exit::Refused,
            _ => Exit::Failed,
        };
        Self { exit, message: error.to_string() }
    }
}

pub(crate) type Outcome<T = Exit> = Result<T, Refusal>;

pub async fn run(mut inputs: SettingInputs, console: &mut Console<'_>) -> Exit {
    let command = take_command(&mut inputs.arguments);
    let outcome = match command.as_deref().unwrap_or("serve") {
        "serve" => Box::pin(serve::run(inputs, console)).await,
        "connect" => Box::pin(connect::run(inputs, console)).await,
        "disconnect" => Box::pin(disconnect::run(inputs, console)).await,
        "migrate-db" => Box::pin(migrate_database(&inputs, console)).await,
        "migrate-storage" => Box::pin(migrate_storage::run(inputs, console)).await,
        "admin" => Box::pin(admin::run(inputs, console)).await,
        "domains" => Box::pin(domains::run(inputs, console, None)).await,
        "secrets" => Box::pin(secrets::run(inputs, console)).await,
        "mail" => mail::run(inputs, console).await,
        "mcp" => mcp::run(inputs).await,
        "--healthcheck" => Ok(check_health(&LoadedSettings::load(&inputs).settings.dashboard).await),
        "--version" => {
            console.say(eggmail_core::VERSION);
            Ok(Exit::Success)
        }
        unknown => Err(Refusal::usage(format!("Unknown command '{unknown}'. Commands: {COMMANDS}."))),
    };
    outcome.unwrap_or_else(|refusal| {
        console.complain(refusal.message);
        refusal.exit
    })
}

pub fn take_command(arguments: &mut Vec<String>) -> Option<String> {
    let is_command =
        |argument: &String| !argument.starts_with("--") || matches!(argument.as_str(), "--healthcheck" | "--version");
    arguments.iter().position(is_command).map(|position| arguments.remove(position))
}

pub(crate) fn load_settings(inputs: &SettingInputs) -> Outcome<LoadedSettings> {
    let loaded = LoadedSettings::load(inputs);
    if loaded.is_valid() { Ok(loaded) } else { Err(Refusal::bad_settings(&loaded.problems)) }
}

async fn migrate_database(inputs: &SettingInputs, console: &mut Console<'_>) -> Outcome {
    let mut options = load_settings(inputs)?.settings.storage;
    options.postgres.auto_migrate = true;
    let _lock = offline_storage::own_data_directory(&options, STOP_THE_SERVER)?;
    let clock = Arc::new(SystemClock);
    let log = Arc::new(ConsoleLog::to_standard_output(LogLevel::Information, Arc::clone(&clock) as _));
    let trusted_roots = trusted_roots::load(&*log);
    let ready = format!("storage ready: backend {:?}, history {:?}", options.backend, options.history.mode);
    Storage::open(options, StorageEnvironment { clock, log, trusted_roots }).await?.close().await;
    console.say(ready);
    Ok(Exit::Success)
}

async fn check_health(dashboard: &DashboardSettings) -> Exit {
    let address = match dashboard.bind_address {
        IpAddr::V4(address) if address.is_unspecified() => Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(Ipv6Addr::UNSPECIFIED) => Ipv4Addr::LOCALHOST.into(),
        address => address,
    };
    let address = SocketAddr::new(address, dashboard.http_port);
    let client = HttpClient::start(RootCertStore::empty(), HttpClientOptions::default());
    let (Ok(url), Ok(client)) = (Url::parse(&format!("http://{address}/healthz")), client) else {
        return Exit::Failed;
    };
    let request = HttpRequest {
        method: Method::GET,
        url: &url,
        headers: HeaderMap::new(),
        body: Bytes::new(),
        reach: Reach::Anywhere,
    };
    match tokio::time::timeout(HEALTH_CHECK_TIMEOUT, client.send(request)).await {
        Ok(Ok(response)) if response.status.is_success() => Exit::Success,
        _ => Exit::Failed,
    }
}
