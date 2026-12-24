use std::io::{self, Write};
use std::net::{Ipv4Addr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::Duration;

use eggmail_core::SystemClock;
use eggmail_core::message_trace::MessageTracer;
use eggmail_delivery::PortOfHost;
use eggmail_http_client::{HttpClient, HttpClientOptions};
use eggmail_server::commands::connect::{self, WantedConnection};
use eggmail_server::commands::{Console, Exit, Refusal, disconnect, domains};
use eggmail_server::network::Network;
use eggmail_server::serve::{Server, Surroundings};
use eggmail_server::settings::LoadedSettings;
use eggmail_server::settings::layers::{BootstrapFile, SettingInputs};
use eggmail_server::tls::material::pem_of;
use eggmail_server::web::server::{WebLimits, WebServer, WebServerOptions};
use eggmail_server::web::trusted_proxies::TrustedProxies;
use eggmail_storage::records::{DashboardRole, DomainStatus, MailFolderRole, MailMessage, MailUids, Mailbox};
use eggmail_storage::{Storage, StorageEnvironment};
use eggmail_testkit::{
    LocalhostTls, LoopbackHttp, PostgresDatabase, Random, RecordedLog, ScriptedHttps, StaticDns, TcpProxy, accelerated,
    http_response, https_response,
};
use rustls::RootCertStore;
use serde_json::json;

use crate::action_rig::eventually;
use crate::agent_rig::Agent;
use crate::api_rig::{Client, items_of};
use crate::certificate_samples::key_pem;
use crate::gateway_rig::{GATEWAY_HOST, GATEWAY_ON};
use crate::mailbox_rig::mailbox_of;
use crate::mailbox_sending::header_of;
use crate::runtime_rig::{RECIPIENT, ServerRig, World};
use crate::server_start::ONLY_FREE_PORTS;
use crate::stores::{SECOND, TestStore, lines_of, only};

const DOMAIN: &str = "example.org";
const LAPTOP: &str = "laptop@example.org";
const SALES: &str = "sales@example.org";
const STRANGER: &str = "stranger@dest.example";
const ON_THE_SHARED_DOMAIN: [(&str, &str); 1] = [("Gateway:SharedDomain", DOMAIN)];
const RECEIVES_FROM_THIS_COMPUTER: [(&str, &str); 3] = [
    ("Inbound:MaxMessagesPerMinute", "1000000"),
    ("Inbound:MaxMessagesPerMinutePerRemote", "1000000"),
    ("Inbound:CheckSpfForInternalClients", "true"),
];
const HOME_SETTINGS: [&str; 4] = [
    "--Dashboard:BindAddress=127.0.0.1",
    "--Delivery:AllowPrivateMxAddresses=true",
    "--Delivery:PollInterval=00:00:00.030",
    "--Backup:Enabled=false",
];
const LINK_REQUESTS: &str = "/api/v1/mail/link-requests";
const LINKED_SERVERS: &str = "/api/v1/mail/linked-servers";
const CLOSED_PORT: u16 = 1;

static GATEWAY_TLS: LazyLock<LocalhostTls> = LazyLock::new(|| LocalhostTls::for_host(GATEWAY_HOST));

fn on_this_computer(port: u16) -> (String, u16) {
    ("127.0.0.1".to_owned(), port)
}

fn letter(subject: &str) -> String {
    format!(
        "From: Rosa <{RECIPIENT}>\r\nTo: {LAPTOP}\r\nSubject: {subject}\r\nMessage-ID: <{subject}@dest.example>\r\n\
         Date: Mon, 12 Oct 2026 12:30:00 +0000\r\n\r\nHow are you?\r\n"
    )
}

#[derive(Clone, Default)]
struct SharedText(Arc<Mutex<Vec<u8>>>);

impl SharedText {
    fn text(&self) -> String {
        let written = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        String::from_utf8_lossy(&written).into_owned()
    }

    async fn code(&self) -> String {
        eventually("the command shows a code", async || self.text().contains("Waiting for you")).await;
        let text = self.text();
        let (_, code) = text.split_once("?code=").expect("the page to open has the code");
        code.split_whitespace().next().expect("a code").to_owned()
    }
}

impl Write for SharedText {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).write(bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

struct Doors {
    web: TcpProxy,
    submissions: TcpProxy,
}

struct GatewayServer {
    rig: ServerRig,
    web: WebServer,
    doors: Doors,
}

impl Doors {
    fn lead_to(&self, rig: &ServerRig, web: &WebServer) {
        self.web.lead_to(on_this_computer(web.http_address().port()));
        self.submissions.lead_to(on_this_computer(rig.listener("submissions").port()));
    }
}

fn website_of(rig: &ServerRig) -> WebServer {
    let options = WebServerOptions {
        http: SocketAddr::from((Ipv4Addr::LOCALHOST, 0)),
        https: None,
        admin_keys: None,
        trusted_proxies: TrustedProxies::default(),
        limits: WebLimits::default(),
    };
    let site = Arc::clone(&rig.runtime.api).router();
    let certificates = LocalhostTls::shared().server_certificates();
    WebServer::start(&options, site, certificates, rig.log.clone()).expect("the web server starts")
}

impl GatewayServer {
    async fn start(store: TestStore, settings: &[(&str, &str)]) -> Self {
        let doors = Doors {
            web: TcpProxy::start(on_this_computer(CLOSED_PORT)).await,
            submissions: TcpProxy::start(on_this_computer(CLOSED_PORT)).await,
        };
        let chain_file = store.write_file("gateway.crt", pem_of(&GATEWAY_TLS.certificate.encoded));
        let key_file = store.write_file("gateway.key", key_pem(&GATEWAY_TLS.certificate));
        let submission_port = doors.submissions.port().to_string();
        let places = [
            ("MailClients:SubmissionPort", submission_port.as_str()),
            ("Tls:CertificatePath", chain_file.to_str().expect("the path is text")),
            ("Tls:KeyPath", key_file.to_str().expect("the path is text")),
        ];
        let world = World::new(store).await.with_settings(&GATEWAY_ON).with_settings(&RECEIVES_FROM_THIS_COMPUTER);
        let world = world.with_settings(&places).with_settings(settings);
        world.add_user("owner", DashboardRole::Tenant, Some(&world.acme)).await;
        world.internet.dns.txt("dest.example", "v=spf1 ip4:127.0.0.1 -all");
        let rig = world.start().await;
        let web = website_of(&rig);
        doors.lead_to(&rig, &web);
        Self { rig, web, doors }
    }

    async fn restart(self) -> Self {
        let Self { rig, web, doors } = self;
        web.stop(SECOND).await;
        let rig = rig.restart().await;
        let web = website_of(&rig);
        doors.lead_to(&rig, &web);
        Self { rig, web, doors }
    }

    async fn shut_down(self) {
        self.web.stop(SECOND).await;
        self.rig.shut_down().await;
    }

    fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.doors.web.port())
    }

    async fn owner(&self) -> Client {
        self.rig.signed_in_to(Arc::clone(&self.rig.runtime.api).router(), "owner").await
    }

    async fn deliver(&self, recipient: &str, subject: &str) {
        let is_taken = async || self.rig.receive(RECIPIENT, recipient, &letter(subject)).await.code() == 250;
        eventually("the gateway takes the message", is_taken).await;
    }

    async fn holds_nothing(&self) {
        let is_empty = async || {
            let held = self.rig.inbound.held_gateway_mail(None).await.expect("the held mail is readable");
            held.iter().all(|held| held.messages == 0)
        };
        eventually("no mail waits at the gateway", is_empty).await;
    }

    async fn sent_to(&self, recipient: &str) -> (String, String) {
        let remote = &self.rig.internet.remote;
        eventually("the mail leaves the gateway", async || !remote.messages_to(recipient).is_empty()).await;
        let message = only(remote.messages_to(recipient));
        (message.sender.clone(), message.text())
    }
}

struct Home {
    inputs: SettingInputs,
    network: Network,
    log: Arc<RecordedLog>,
    directory: PathBuf,
    database: Option<PostgresDatabase>,
}

struct RunningHome {
    server: Server,
}

impl Home {
    async fn beside(store: &TestStore) -> Self {
        let directory = store.directory().to_path_buf();
        let database = match &store.database {
            Some(_) => Some(PostgresDatabase::create().await.expect("a second database")),
            None => None,
        };
        let mut arguments: Vec<_> =
            ONLY_FREE_PORTS.iter().chain(&HOME_SETTINGS).map(|argument| (*argument).to_owned()).collect();
        arguments.push(format!("--Sqlite:DataDirectory={}", directory.join("home").display()));
        if let Some(database) = &database {
            let connection = database.connection_string();
            arguments.push("--Storage:Backend=Postgres".to_owned());
            arguments.push(format!("--Storage:Postgres:OwnerConnectionString={connection}"));
            arguments.push(format!("--Storage:Postgres:RuntimeConnectionString={connection}"));
        }

        let dns = StaticDns::default();
        dns.address(GATEWAY_HOST, "127.0.0.1");
        let http = HttpClient::start(RootCertStore::empty(), HttpClientOptions::default());
        let network = Network {
            dns: Arc::new(dns),
            http: http.expect("an HTTP client"),
            https: ScriptedHttps::answering(|_| Ok(https_response(404, "", ""))),
            trusted_roots: Arc::new(GATEWAY_TLS.trusted_roots()),
            remote_port: PortOfHost::always(CLOSED_PORT),
            microsoft: None,
            assumed_client: None,
        };
        let inputs = SettingInputs { arguments, bootstrap_file: BootstrapFile::Ignored, ..SettingInputs::default() };
        Self { inputs, network, log: Arc::default(), directory, database }
    }

    async fn set_up(&self, wanted: &WantedConnection, output: &SharedText) -> Result<(), Refusal> {
        let (mut output, mut error) = (output.clone(), SharedText::default());
        let mut console = Console { output: &mut output, error: &mut error };
        connect::set_up(&self.inputs, wanted, self.network.http.clone(), &mut console).await
    }

    async fn connect(&self, gateway: &GatewayServer, address: &str) -> Agent {
        let output = SharedText::default();
        let key_file = self.directory.join("agent.key");
        let wanted = WantedConnection { agent_key_file: Some(key_file.clone()), ..wanted(&gateway.url()) };
        let approve = async {
            let approval = json!({ "code": output.code().await, "address": address });
            gateway.owner().await.post(LINKED_SERVERS, approval).await.is_created();
        };
        let (connected, ()) = tokio::join!(self.set_up(&wanted, &output), approve);
        connected.unwrap_or_else(|refusal| panic!("the server is connected: {refusal:?}"));
        let told = output.text();
        assert!(told.contains(&format!("This server receives and sends the mail of {address}.")), "{told}");
        let key = std::fs::read_to_string(&key_file).expect("the key file is written");
        assert!(key.starts_with("egmk_") && !told.contains(key.trim()), "{told}");
        Agent { id: String::new(), client: Client::of(axum::Router::new()).with_key(key.trim()) }
    }

    async fn disconnect(&self, server: &str) -> Result<String, Refusal> {
        let (mut output, mut error) = (SharedText::default(), SharedText::default());
        let mut console = Console { output: &mut output, error: &mut error };
        disconnect::end(&self.inputs, server, self.network.http.clone(), &mut console).await?;
        Ok(output.text())
    }

    async fn records(&self) -> Result<String, Refusal> {
        let (mut output, mut error) = (SharedText::default(), SharedText::default());
        let mut console = Console { output: &mut output, error: &mut error };
        let mut inputs = self.inputs.clone();
        inputs.arguments.splice(0..0, ["records".to_owned(), DOMAIN.to_owned()]);
        domains::run(inputs, &mut console, None).await?;
        Ok(output.text())
    }

    async fn storage(&self) -> Storage {
        let options = LoadedSettings::load(&self.inputs).settings.storage;
        Storage::open(options, StorageEnvironment::default()).await.expect("the storage opens")
    }

    async fn start(&self) -> RunningHome {
        let surroundings = Surroundings {
            clock: Arc::new(SystemClock),
            log: self.log.clone(),
            tracer: MessageTracer::disabled(),
            trusted_roots: Arc::new(RootCertStore::empty()),
            network: Some(self.network.clone()),
        };
        let loaded = LoadedSettings::load(&self.inputs);
        assert!(loaded.is_valid(), "{:?}", loaded.problems);
        let (mut output, mut error) = (Vec::new(), Vec::new());
        let mut console = Console { output: &mut output, error: &mut error };
        let server = Server::start(&self.inputs, loaded, surroundings, &mut console).await;
        RunningHome { server: server.unwrap_or_else(|refusal| panic!("the server starts: {refusal:?}")) }
    }

    async fn remove(self) {
        if let Some(database) = self.database {
            database.remove().await;
        }
    }
}

fn wanted(server: &str) -> WantedConnection {
    WantedConnection { server: server.to_owned(), name: "Laptop".to_owned(), tenant_slug: None, agent_key_file: None }
}

impl RunningHome {
    fn storage(&self) -> &Storage {
        &self.server.runtime.parts.storage
    }

    fn agent(&self, agent: Agent) -> Agent {
        Agent { client: agent.client.through(&Arc::clone(&self.server.runtime.api).router()), ..agent }
    }

    async fn mailbox(&self, address: &str) -> Mailbox {
        let mailbox = self.storage().config.mailbox_by_address(address).await.expect("the mailboxes are readable");
        mailbox.unwrap_or_else(|| panic!("no mailbox {address}"))
    }

    async fn open_mailbox(&self, address: &str) {
        let first = self.mailbox(LAPTOP).await;
        let tenants = self.storage().config.tenants().await.expect("the tenants are readable");
        let mailbox = Mailbox { domain_id: first.domain_id, ..mailbox_of(&only(tenants), address) };
        self.storage().config.add_mailbox(&mailbox, &[], &[]).await.expect("the mailbox is added");
    }

    async fn inbox(&self, address: &str) -> Vec<MailMessage> {
        let (mailbox, mail) = (self.mailbox(address).await, &self.storage().mail);
        let folders = mail.folders(mailbox.id).await.expect("the folders are readable");
        let Some(inbox) = folders.into_iter().find(|folder| folder.role == MailFolderRole::Inbox) else {
            return Vec::new();
        };
        let messages = mail.folder_messages(mailbox.id, inbox.id, &MailUids::ALL, 0, 200).await;
        messages.expect("the inbox is readable")
    }

    async fn receives(&self, address: &str, subjects: &[String]) {
        let is_complete = async || self.inbox(address).await.len() >= subjects.len();
        eventually("the mail comes home", is_complete).await;
        let mut received: Vec<_> =
            self.inbox(address).await.into_iter().map(|message| message.subject.unwrap_or_default()).collect();
        received.sort();
        let mut expected = subjects.to_vec();
        expected.sort();
        assert_eq!(received, expected);
    }

    async fn stop(self) {
        self.server.stop().await;
    }
}

fn named(subjects: &[&str]) -> Vec<String> {
    subjects.iter().map(|subject| (*subject).to_owned()).collect()
}

on_both_stores! {
    async fn an_agent_at_home_receives_and_answers_mail_through_a_gateway(store) {
        let home = Home::beside(&store).await;
        let gateway = GatewayServer::start(store, &ON_THE_SHARED_DOMAIN).await;
        let agent = home.connect(&gateway, LAPTOP).await;
        let running = home.start().await;
        let agent = running.agent(agent);
        gateway.deliver(LAPTOP, "Hello").await;
        running.receives(LAPTOP, &named(&["Hello"])).await;
        gateway.holds_nothing().await;

        let found = agent.call("search_messages", json!({ "query": "from:rosa" })).await.is_done();
        let [message] = items_of(&found["messages"]) else {
            panic!("one message is expected: {found}");
        };
        let answer = json!({ "message_id": message["message_id"], "text": "Very well." });
        assert_eq!(agent.call("reply", answer).await.is_done()["status"], "sent");
        let (sender, text) = gateway.sent_to(RECIPIENT).await;
        assert_eq!(sender, LAPTOP);
        assert_eq!(header_of(&text, "In-Reply-To").as_deref(), Some("<Hello@dest.example>"));
        assert!(header_of(&text, "From").is_some_and(|from| from.contains(LAPTOP)), "{text}");
        assert!(text.contains("Very well."), "{text}");

        running.stop().await;
        gateway.shut_down().await;
        home.remove().await;
    }

    async fn no_message_is_lost_or_doubled_when_the_link_breaks_again_and_again(store) {
        let home = Home::beside(&store).await;
        let mut gateway = GatewayServer::start(store, &ON_THE_SHARED_DOMAIN).await;
        home.connect(&gateway, LAPTOP).await;
        let running = home.start().await;
        gateway.deliver(LAPTOP, "message-0").await;
        let mut subjects = named(&["message-0"]);
        let mut random = Random::new(accelerated::seed(133));
        for number in 1..=accelerated::scaled(12) {
            let subject = format!("message-{number}");
            gateway.deliver(LAPTOP, &subject).await;
            subjects.push(subject);
            tokio::time::sleep(Duration::from_millis(random.below(30) as u64)).await;
            if random.chance(2) {
                gateway.doors.web.cut().await;
                tokio::time::sleep(Duration::from_millis(random.below(200) as u64)).await;
                gateway.doors.web.restore().await;
            }
        }

        gateway.holds_nothing().await;
        running.receives(LAPTOP, &subjects).await;
        running.stop().await;
        gateway.shut_down().await;
        home.remove().await;
    }

    async fn mail_waits_while_the_server_at_home_is_off_and_the_gateway_restarts(store) {
        let home = Home::beside(&store).await;
        let gateway = GatewayServer::start(store, &ON_THE_SHARED_DOMAIN).await;
        home.connect(&gateway, LAPTOP).await;
        gateway.deliver(LAPTOP, "first").await;
        let gateway = gateway.restart().await;
        gateway.deliver(LAPTOP, "second").await;

        let output = SharedText::default();
        home.set_up(&wanted(&gateway.url()), &output).await.expect("the link still works");
        assert!(!output.text().contains("Open this page"), "{}", output.text());
        let running = home.start().await;
        running.receives(LAPTOP, &named(&["first", "second"])).await;
        gateway.holds_nothing().await;
        running.stop().await;
        gateway.shut_down().await;
        home.remove().await;
    }

    async fn a_domain_of_its_own_gives_the_server_at_home_every_address(store) {
        let home = Home::beside(&store).await;
        let gateway = GatewayServer::start(store, &[]).await;
        let agent = home.connect(&gateway, LAPTOP).await;
        let running = home.start().await;
        gateway.deliver(LAPTOP, "first").await;
        running.receives(LAPTOP, &named(&["first"])).await;
        running.open_mailbox(SALES).await;
        gateway.deliver(LAPTOP, "second").await;
        gateway.deliver(SALES, "third").await;
        running.receives(LAPTOP, &named(&["first", "second"])).await;
        running.receives(SALES, &named(&["third"])).await;

        let message = json!({ "to": [STRANGER], "subject": "Offer", "text": "Two boxes" });
        assert_eq!(running.agent(agent).call("send_message", message).await.is_done()["status"], "sent");
        assert_eq!(gateway.sent_to(STRANGER).await.0, LAPTOP);
        running.stop().await;
        gateway.shut_down().await;
        home.remove().await;
    }

    async fn a_disconnected_server_stands_on_its_own_again(store) {
        let home = Home::beside(&store).await;
        let gateway = GatewayServer::start(store, &[]).await;
        home.connect(&gateway, LAPTOP).await;
        let refusal = home.records().await.expect_err("the gateway publishes the records");
        assert!(refusal.message.contains(&gateway.url()), "{refusal:?}");

        let told = home.disconnect(&gateway.url()).await.expect("the server is disconnected");
        assert!(told.contains("mta domains records"), "{told}");
        assert!(gateway.rig.config.gateway_links().await.expect("the links are readable").is_empty());
        let storage = home.storage().await;
        assert!(storage.config.gateway_connections().await.expect("the connections are readable").is_empty());
        assert!(storage.config.relay_routes().await.expect("the relay routes are readable").is_empty());
        let domain = storage.config.find_domain(DOMAIN).await.expect("the domains are readable");
        assert_eq!(domain.expect("the domain stays").status, DomainStatus::Pending);
        storage.close().await;
        assert!(home.records().await.expect("the records are shown").contains("_domainkey"));
        let again = home.disconnect(&gateway.url()).await.expect_err("there is no connection");
        assert!(again.exit == Exit::Failed && again.message.contains("not connected to"), "{again:?}");
        gateway.shut_down().await;
        home.remove().await;
    }

    async fn a_request_that_is_turned_down_connects_nothing(store) {
        let home = Home::beside(&store).await;
        let gateway = GatewayServer::start(store, &ON_THE_SHARED_DOMAIN).await;
        let (output, wanted) = (SharedText::default(), wanted(&gateway.url()));
        let turn_down = async {
            let path = format!("{LINK_REQUESTS}/{}", output.code().await);
            gateway.owner().await.delete(&path).await.has_no_content();
        };
        let (connected, ()) = tokio::join!(home.set_up(&wanted, &output), turn_down);
        assert_eq!(connected.expect_err("the request is turned down").exit, Exit::Refused);
        let storage = home.storage().await;
        assert!(storage.config.gateway_connections().await.expect("the connections are readable").is_empty());
        assert!(storage.config.domains(None).await.expect("the domains are readable").is_empty());
        storage.close().await;
        gateway.shut_down().await;
        home.remove().await;
    }
}

on_sqlite_store! {
    async fn a_command_that_cannot_work_says_so_before_it_asks_anyone(store) {
        let home = Home::beside(&store).await;
        let old_key = store.write_file("old.key", "a key");
        let website = LoopbackHttp::answering(http_response(404, "")).await;
        let (nowhere, no_gateway) = (format!("http://127.0.0.1:{CLOSED_PORT}"), website.url(""));
        let cases = [
            (wanted(&nowhere), Exit::Failed),
            (wanted(&no_gateway), Exit::Failed),
            (WantedConnection { agent_key_file: Some(old_key.clone()), ..wanted(&no_gateway) }, Exit::Usage),
            (WantedConnection { tenant_slug: Some("nobody".to_owned()), ..wanted(&no_gateway) }, Exit::Usage),
        ];
        for (wanted, exit) in cases {
            let output = SharedText::default();
            let refusal = home.set_up(&wanted, &output).await.expect_err("the command is refused");
            assert_eq!((refusal.exit, output.text().as_str()), (exit, ""), "{wanted:?}: {refusal:?}");
        }

        assert_eq!(website.call_count(), 1);
        assert_eq!(std::fs::read_to_string(&old_key).expect("the old key stays"), "a key");
        let running = home.start().await;
        let refusal = home.set_up(&wanted(&no_gateway), &SharedText::default()).await.expect_err("it is running");
        assert_eq!(refusal.exit, Exit::NotReady);
        assert_eq!(home.disconnect(&no_gateway).await.expect_err("it is running").exit, Exit::NotReady);
        running.stop().await;
        assert!(!lines_of(&home.log).iter().any(|line| line.contains("gateway connection")));
    }
}
