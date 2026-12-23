use std::env;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use eggmail_core::message_trace::MessageTracer;
use eggmail_core::{NullLog, SystemClock};
use eggmail_delivery::PortOfHost;
use eggmail_http_client::{HttpClient, HttpClientOptions, HttpsRequests, Reach};
use eggmail_server::ingest::MailSubmission;
use eggmail_server::network::Network;
use eggmail_server::runtime::services::RunningServices;
use eggmail_server::runtime::{Runtime, RuntimeParts};
use eggmail_server::settings::LoadedSettings;
use eggmail_server::settings::layers::{SettingLayer, SettingLayers, SettingSource};
use eggmail_server::startup::gate::StartMode;
use eggmail_smtp_server::SmtpServer;
use eggmail_storage::options::StorageBackend;
use eggmail_storage::{Storage, StorageEnvironment};
use eggmail_testkit::{PlainSecrets, StaticDns};
use rustls::RootCertStore;
use tempfile::TempDir;
use tokio::time::{Instant, sleep};

use super::{POSTGRES_VARIABLE, PipelineOptions};
use crate::Result;
use crate::customer::Customer;
use crate::sink::{Sink, SinkOptions};

const LISTENER: &str = "submission";
const DESTINATION_HOST: &str = "mx.dest.test";
const BETWEEN_LOOKS: Duration = Duration::from_millis(20);
const LONGEST_STANDSTILL: Duration = Duration::from_secs(60);
const TIME_TO_CLOSE: Duration = Duration::from_secs(5);

const FIXED_SETTINGS: [(&str, &str); 21] = [
    ("Hostname", "bench.local"),
    ("Smtp:MaxConnections", "4096"),
    ("Smtp:MaxConnectionsPerIp", "4096"),
    ("Smtp:Listeners:submission:Port", "0"),
    ("Smtp:Listeners:submission:BindAddress", "127.0.0.1"),
    ("Smtp:Listeners:submissions:Enabled", "false"),
    ("Smtp:Listeners:alternate:Enabled", "false"),
    ("Smtp:Listeners:bounce:Port", "0"),
    ("Smtp:Listeners:bounce:BindAddress", "127.0.0.1"),
    ("Imap:Enabled", "false"),
    ("Delivery:BounceDomain", "bounces.bench.local"),
    ("Delivery:AllowPrivateMxAddresses", "true"),
    ("Delivery:Workers", "64"),
    ("Delivery:Throttle:MaxConnections", "64"),
    ("Delivery:Throttle:InitialConnections", "64"),
    ("Delivery:Throttle:MaxMessagesPerMinute", "100000000"),
    ("Delivery:Throttle:InitialMessagesPerMinute", "100000000"),
    ("Delivery:Throttle:MaxMessagesPerConnection", "10000"),
    ("Tls:ReportingEnabled", "false"),
    ("Backup:Enabled", "false"),
    ("Acme:Enabled", "false"),
];

pub(super) struct BenchServer {
    runtime: Arc<Runtime>,
    sink: Sink,
    running: Running,
    _directory: TempDir,
}

enum Running {
    Nothing,
    WithoutDelivery(SmtpServer),
    Everything(RunningServices),
}

impl BenchServer {
    pub(super) async fn build(options: &PipelineOptions) -> Result<Self> {
        let directory = tempfile::tempdir()?;
        let sink = Sink::start(&SinkOptions::default())?;
        let settings = settings(options, directory.path())?;
        let storage = Arc::new(Storage::open(settings.settings.storage.clone(), StorageEnvironment::default()).await?);
        Customer::create(&storage.config).await?;
        let parts = RuntimeParts {
            settings: Arc::new(settings),
            storage,
            clock: Arc::new(SystemClock),
            log: Arc::new(NullLog),
            tracer: MessageTracer::disabled(),
            secrets: Arc::new(PlainSecrets),
            network: network(sink.address().port())?,
            start_mode: StartMode::Normal,
        };
        let runtime = Arc::new(Runtime::build(parts).await?);
        Ok(Self { runtime, sink, running: Running::Nothing, _directory: directory })
    }

    pub(super) fn start_without_delivery(&mut self) -> Result<()> {
        let runtime = &self.runtime;
        let mail = MailSubmission {
            app_passwords: runtime.mail_access.app_passwords.clone(),
            sender: Arc::clone(&runtime.mailbox_sender),
        };
        let listeners = runtime.intake.open_listeners(
            &runtime.parts,
            Arc::clone(&runtime.certificates) as _,
            runtime.mail_gate.clone(),
            mail,
        )?;
        self.running = Running::WithoutDelivery(listeners);
        Ok(())
    }

    pub(super) async fn start(&mut self) -> Result<()> {
        self.running = Running::Everything(RunningServices::start(Arc::clone(&self.runtime)).await?);
        Ok(())
    }

    pub(super) async fn stop(&mut self) {
        match std::mem::replace(&mut self.running, Running::Nothing) {
            Running::Nothing => {}
            Running::WithoutDelivery(listeners) => listeners.stop(TIME_TO_CLOSE).await,
            Running::Everything(services) => services.stop().await,
        }
    }

    pub(super) async fn close(mut self) {
        self.stop().await;
        self.runtime.parts.storage.close().await;
        self.sink.stop().await;
    }

    pub(super) fn port(&self) -> u16 {
        let listeners = match &self.running {
            Running::Nothing => None,
            Running::WithoutDelivery(listeners) => Some(listeners),
            Running::Everything(services) => Some(services.listeners()),
        };
        let address = listeners.and_then(|listeners| listeners.address_of(LISTENER));
        address.expect("the submission listener is open").port()
    }

    pub(super) fn delivered_recipients(&self) -> u64 {
        self.sink.recipients()
    }

    pub(super) async fn wait_for_recipients(&self, expected: u64) -> Result<()> {
        let mut last = (self.sink.recipients(), Instant::now());
        while last.0 < expected {
            sleep(BETWEEN_LOOKS).await;
            let recipients = self.sink.recipients();
            if recipients > last.0 {
                last = (recipients, Instant::now());
            } else if last.1.elapsed() > LONGEST_STANDSTILL {
                return Err(format!("delivery stands still at {recipients} of {expected} recipients").into());
            }
        }

        Ok(())
    }
}

fn settings(options: &PipelineOptions, directory: &Path) -> Result<LoadedSettings> {
    let mut values: Vec<(&str, String)> = FIXED_SETTINGS.map(|(key, value)| (key, value.to_owned())).to_vec();
    let (mode, allows_insecure_auth) = if options.offers_tls { ("StartTls", false) } else { ("Plain", true) };
    values.extend([
        ("Smtp:Listeners:submission:Mode", mode.to_owned()),
        ("Smtp:Listeners:submission:AllowInsecureAuth", allows_insecure_auth.to_string()),
        ("Delivery:MaxIdleConnectionsPerTarget", options.idle_connections.to_string()),
        ("Storage:Backend", options.backend.name().to_owned()),
        ("Sqlite:DataDirectory", directory.display().to_string()),
        ("Sqlite:SyncMode", options.sync_mode.name().to_owned()),
        ("History:Mode", options.history.name().to_owned()),
        ("Content:Mode", if options.retains_content { "Retain" } else { "None" }.to_owned()),
    ]);
    if options.backend == StorageBackend::Postgres {
        let database = env::var(POSTGRES_VARIABLE)
            .map_err(|_| format!("set {POSTGRES_VARIABLE} to the connection string of an empty database"))?;
        values.push(("Storage:Postgres:RuntimeConnectionString", database));
    }

    let values = values.iter().map(|(key, value)| (*key, value.as_str()));
    let layers = SettingLayers::of(vec![SettingLayer::new(SettingSource::CommandLine, values)]);
    let settings = LoadedSettings::of_layers(layers);
    if settings.is_valid() { Ok(settings) } else { Err(settings.problems.join("\n").into()) }
}

fn network(sink_port: u16) -> Result<Network> {
    let dns = StaticDns::default();
    dns.mx("dest.test", 10, DESTINATION_HOST).address(DESTINATION_HOST, "127.0.0.1");
    let http = HttpClient::start(RootCertStore::empty(), HttpClientOptions::default())?;
    Ok(Network {
        dns: Arc::new(dns),
        https: Arc::new(HttpsRequests::new(http.clone(), Reach::public())),
        http,
        trusted_roots: Arc::new(RootCertStore::empty()),
        remote_port: PortOfHost::always(sink_port),
        microsoft: None,
        assumed_client: None,
    })
}
