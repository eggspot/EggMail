use std::net::SocketAddr;
use std::sync::Arc;

use eggmail_core::message_trace::MessageTracer;
use eggmail_core::{LogLevel, SystemClock};
use eggmail_delivery::PortOfHost;
use eggmail_http_client::{HttpClient, HttpClientOptions};
use eggmail_server::commands::{Console, Exit, Refusal};
use eggmail_server::network::Network;
use eggmail_server::serve::{Server, Surroundings};
use eggmail_server::settings::LoadedSettings;
use eggmail_server::settings::layers::{BootstrapFile, SettingInputs};
use eggmail_server::startup::first_administrator::{NOTICE_END, NOTICE_START};
use eggmail_testkit::{RawSmtpClient, RecordedLog, ScriptedHttps, StaticDns, https_response};
use rustls::RootCertStore;
use tempfile::TempDir;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use crate::stores::lines_of;

pub(crate) const ONLY_FREE_PORTS: [&str; 12] = [
    "--Smtp:Listeners:submission:Port=0",
    "--Smtp:Listeners:submission:BindAddress=127.0.0.1",
    "--Smtp:Listeners:submissions:Port=0",
    "--Smtp:Listeners:submissions:BindAddress=127.0.0.1",
    "--Smtp:Listeners:alternate:Port=0",
    "--Smtp:Listeners:alternate:BindAddress=127.0.0.1",
    "--Smtp:Listeners:bounce:Port=0",
    "--Smtp:Listeners:bounce:BindAddress=127.0.0.1",
    "--Imap:Port=0",
    "--Imap:BindAddress=127.0.0.1",
    "--Dashboard:HttpPort=0",
    "--Dashboard:HttpsPort=0",
];
const ONLY_THIS_COMPUTER: &str = "--Dashboard:BindAddress=127.0.0.1";

struct Machine {
    directory: TempDir,
    log: Arc<RecordedLog>,
}

struct Started {
    server: Server,
    output: String,
}

impl Machine {
    fn new() -> Self {
        Self { directory: tempfile::tempdir().expect("a temporary folder"), log: Arc::default() }
    }

    fn surroundings(&self) -> Surroundings {
        let trusted_roots = Arc::new(RootCertStore::empty());
        let http = HttpClient::start(RootCertStore::empty(), HttpClientOptions::default());
        let network = Network {
            dns: Arc::new(StaticDns::default()),
            http: http.expect("an HTTP client"),
            https: ScriptedHttps::answering(|_| Ok(https_response(404, "", ""))),
            trusted_roots: Arc::clone(&trusted_roots),
            remote_port: PortOfHost::always(1),
            microsoft: None,
            assumed_client: None,
        };
        Surroundings {
            clock: Arc::new(SystemClock),
            log: self.log.clone(),
            tracer: MessageTracer::disabled(),
            trusted_roots,
            network: Some(network),
        }
    }

    async fn start(&self, arguments: &[&str]) -> Result<Started, Refusal> {
        let data_directory = format!("--Sqlite:DataDirectory={}", self.directory.path().join("data").display());
        let chosen = ONLY_FREE_PORTS.iter().chain([&ONLY_THIS_COMPUTER]).chain(arguments);
        let inputs = SettingInputs {
            arguments: chosen.map(|argument| (*argument).to_owned()).chain([data_directory]).collect(),
            bootstrap_file: BootstrapFile::Ignored,
            ..SettingInputs::default()
        };
        let loaded = LoadedSettings::load(&inputs);
        assert!(loaded.is_valid(), "{:?}", loaded.problems);
        let (mut output, mut error) = (Vec::new(), Vec::new());
        let mut console = Console { output: &mut output, error: &mut error };
        let server = Server::start(&inputs, loaded, self.surroundings(), &mut console).await?;
        Ok(Started { server, output: String::from_utf8(output).expect("the server writes text") })
    }

    async fn started(&self, arguments: &[&str]) -> Started {
        self.start(arguments).await.unwrap_or_else(|refusal| panic!("the server starts: {refusal:?}"))
    }

    async fn refused(&self, arguments: &[&str]) -> Refusal {
        match self.start(arguments).await {
            Ok(_) => panic!("the server starts with {arguments:?}"),
            Err(refusal) => refusal,
        }
    }

    fn write_file(&self, name: &str, content: &str) -> String {
        let path = self.directory.path().join(name);
        std::fs::write(&path, content).expect("a file can be written");
        path.display().to_string()
    }
}

async fn ask(address: SocketAddr, path: &str) -> String {
    let mut stream = TcpStream::connect(address).await.expect("a connection");
    let request = format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n");
    stream.write_all(request.as_bytes()).await.expect("the server reads");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await.expect("an answer");
    answer
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_server_without_any_settings_answers_on_every_port_and_shows_the_first_password_once() {
    let machine = Machine::new();
    let Started { server, output } = machine.started(&[]).await;
    assert!(output.contains(NOTICE_START) && output.contains(NOTICE_END), "{output}");
    assert!(output.contains("user name: admin"), "{output}");
    let health = ask(server.web().http_address(), "/healthz").await;
    assert!(health.starts_with("HTTP/1.1 200 "), "{health}");
    let ready = ask(server.web().http_address(), "/readyz").await;
    assert!(ready.starts_with("HTTP/1.1 200 "), "{ready}");
    assert!(server.web().https_address().is_some());
    let submission = server.services().listeners().address_of("submission").expect("the submission listener");
    let mut client = RawSmtpClient::connect(submission).await;
    client.expect(220).await;
    let http_address = server.web().http_address();
    server.stop().await;
    assert!(TcpStream::connect(http_address).await.is_err(), "the port is closed");

    let Started { server, output } = machine.started(&[]).await;
    assert!(!output.contains(NOTICE_START), "{output}");
    server.stop().await;
    assert!(machine.log.at(LogLevel::Error).is_empty(), "{:?}", machine.log.at(LogLevel::Error));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_wrong_with_the_deployment_stops_the_start_and_the_next_one_works() {
    let machine = Machine::new();
    let short_password = machine.write_file("password", "short");
    let no_password = machine.directory.path().join("missing").display().to_string();
    let cases = [
        (vec![format!("--Dashboard:BootstrapAdminPasswordFile={short_password}")], "EGGMAIL_ADMIN_PASSWORD"),
        (
            vec![
                "--Delivery:Relay:Address=smtp.relay.example:587".to_owned(),
                "--Delivery:Relay:User=eggmail".to_owned(),
                format!("--Delivery:Relay:PasswordFile={no_password}"),
            ],
            "EGGMAIL_RELAY_PASSWORD_FILE",
        ),
    ];
    for (arguments, named) in cases {
        let arguments: Vec<_> = arguments.iter().map(String::as_str).collect();
        let refusal = machine.refused(&arguments).await;
        assert_eq!(refusal.exit, Exit::BadSettings, "{refusal:?}");
        assert!(refusal.message.contains(named), "{refusal:?}");
    }

    machine.started(&[]).await.server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_server_on_the_same_data_directory_is_refused_until_the_first_one_stops() {
    let machine = Machine::new();
    let first = machine.started(&[]).await.server;
    assert_eq!(machine.refused(&[]).await.exit, Exit::NotReady);
    first.stop().await;
    machine.started(&[]).await.server.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_web_port_in_use_fails_the_start_before_any_mail_is_accepted() {
    let machine = Machine::new();
    let occupant = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
    let port = occupant.local_addr().expect("an address").port();
    let refusal = machine.refused(&[&format!("--Dashboard:HttpPort={port}")]).await;
    assert_eq!(refusal.exit, Exit::Failed);
    let is_about_mail = |line: &String| line.contains("listener submission");
    assert!(!lines_of(&machine.log).iter().any(is_about_mail));
    drop(occupant);
}
