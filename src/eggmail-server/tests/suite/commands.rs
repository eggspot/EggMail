use std::path::Path;
use std::sync::Arc;

use eggmail_core::clock::{Clock as _, SystemClock};
use eggmail_core::{NullLog, ids};
use eggmail_dns::DnsResolver;
use eggmail_policy::{VerificationOptions, VerificationSchedule};
use eggmail_server::change_signal::ChangeSignal;
use eggmail_server::commands::{self, Console, Exit, take_command};
use eggmail_server::domains::records::RecordOptions;
use eggmail_server::domains::registration::DomainRegistrar;
use eggmail_server::domains::registration_at_start::register_listed_domains;
use eggmail_server::secrets::key_ring::SecretKeyRing;
use eggmail_server::secrets::key_wrapping::KeyWrapper;
use eggmail_server::security::passwords;
use eggmail_server::settings::layers::{BootstrapFile, SettingInputs};
use eggmail_server::startup::data_directory::DataDirectoryLock;
use eggmail_storage::records::{DashboardRole, EncryptionKey, Setting, Tenant};
use eggmail_storage::{Storage, StorageEnvironment};
use eggmail_testkit::{LoopbackHttp, PlainSecrets, StaticDns, http_response};
use tempfile::TempDir;

use crate::settings_rig::{environment, valid};
use crate::stores::only;

const PASSWORD: &str = "a-long-password";
const BOUNCE_DOMAIN: &str = "--Delivery:BounceDomain=bounces.mail.test";
const OF_THE_SERVER: [&str; 2] = ["--Hostname=mta.mail.test", BOUNCE_DOMAIN];
const FIRST_KEY: &str = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
const SECOND_KEY: &str = "AQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQEBAQE=";

pub(crate) struct Answer {
    pub(crate) exit: Exit,
    pub(crate) output: String,
    pub(crate) error: String,
}

struct Installation {
    directory: TempDir,
}

impl Installation {
    fn new() -> Self {
        Self { directory: tempfile::tempdir().expect("a temporary folder") }
    }

    fn path(&self, name: &str) -> String {
        let path = self.directory.path().join(name);
        path.to_str().expect("the path is text").to_owned()
    }

    fn file(&self, name: &str, content: &str) -> String {
        let path = self.path(name);
        std::fs::write(&path, content).expect("a file can be written");
        path
    }

    async fn storage(&self) -> Storage {
        let options = valid(&[("Sqlite:DataDirectory", &self.path("data"))]).storage;
        Storage::open(options, StorageEnvironment::default()).await.expect("the storage opens")
    }

    fn inputs(&self, arguments: &[&str]) -> SettingInputs {
        let data_directory = format!("--Sqlite:DataDirectory={}", self.path("data"));
        let arguments = arguments.iter().map(|argument| (*argument).to_owned());
        SettingInputs {
            arguments: arguments.chain([data_directory]).collect(),
            bootstrap_file: BootstrapFile::Ignored,
            ..SettingInputs::default()
        }
    }

    async fn run(&self, arguments: &[&str]) -> Answer {
        run(self.inputs(arguments)).await
    }

    async fn check_domain(&self, dns: Arc<dyn DnsResolver>, name: &str) -> Answer {
        let (mut output, mut error) = (Vec::new(), Vec::new());
        let mut console = Console { output: &mut output, error: &mut error };
        let inputs = self.inputs(&["check", name, "--Hostname=mta.mail.test", BOUNCE_DOMAIN]);
        let exit = commands::domains::run(inputs, &mut console, Some(dns)).await.expect("the domain is checked");
        Answer { exit, output: text(output), error: text(error) }
    }
}

fn text(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("a command writes text")
}

pub(crate) async fn run(inputs: SettingInputs) -> Answer {
    let (mut output, mut error) = (Vec::new(), Vec::new());
    let exit = commands::run(inputs, &mut Console { output: &mut output, error: &mut error }).await;
    Answer { exit, output: text(output), error: text(error) }
}

async fn with_domain() -> Installation {
    let installation = Installation::new();
    let storage = installation.storage().await;
    let settings = valid(&[("Hostname", "mta.mail.test"), ("Delivery:BounceDomain", "bounces.mail.test")]);
    let registrar = DomainRegistrar {
        config: storage.config.clone(),
        secrets: Arc::new(PlainSecrets),
        clock: Arc::new(SystemClock),
        options: Arc::new(RecordOptions::of_settings(&settings)),
        schedule: VerificationSchedule::new(VerificationOptions::default()).expect("the defaults are valid"),
        changes: Arc::new(ChangeSignal::default()),
    };
    let report = register_listed_domains(&["example.com".to_owned()], 10, &registrar, &NullLog).await;
    assert_eq!(report.expect("the domain is registered").registered, ["example.com"]);
    storage.close().await;
    installation
}

fn assert_line(output: &str, words: &[&str]) {
    let has_words = |line: &str| line.split_whitespace().collect::<Vec<_>>().starts_with(words);
    assert!(output.lines().any(has_words), "{words:?} is not in {output}");
}

#[test]
fn the_command_is_taken_out_once() {
    let taken = |text: &str| {
        let mut arguments: Vec<_> = text.split_whitespace().map(str::to_owned).collect();
        (take_command(&mut arguments), arguments.join(" "))
    };
    let cases = [
        ("admin create --role admin --user admin", Some("admin"), "create --role admin --user admin"),
        ("--Dashboard:HttpPort=9000", None, "--Dashboard:HttpPort=9000"),
        ("--healthcheck --Dashboard:HttpPort=9000", Some("--healthcheck"), "--Dashboard:HttpPort=9000"),
        ("--version", Some("--version"), ""),
        ("", None, ""),
    ];
    for (text, command, rest) in cases {
        assert_eq!(taken(text), (command.map(str::to_owned), rest.to_owned()), "{text}");
    }
}

#[tokio::test]
async fn the_version_and_unknown_commands_are_answered() {
    let installation = Installation::new();
    let version = installation.run(&["--version"]).await;
    assert_eq!((version.exit, version.output.trim()), (Exit::Success, eggmail_core::VERSION));
    let unknown = installation.run(&["frobnicate"]).await;
    assert_eq!((unknown.exit, unknown.output.as_str()), (Exit::Usage, ""));
    assert!(unknown.error.starts_with("Unknown command 'frobnicate'. Commands: serve"), "{}", unknown.error);
}

#[tokio::test]
async fn bad_settings_stop_every_command() {
    let installation = Installation::new();
    let password = installation.file("password.txt", PASSWORD);
    let commands: [&[&str]; 5] = [
        &["serve"],
        &["migrate-db"],
        &["secrets", "rewrap"],
        &["admin", "create", "--user", "root", "--password-file", &password],
        &["domains", "records", "example.com"],
    ];
    for command in commands {
        let arguments = [command, &["--Smtp:MaxRecipients=many", "--No:Such=1"]].concat();
        let answer = installation.run(&arguments).await;
        assert_eq!(answer.exit, Exit::BadSettings, "{command:?}");
        assert!(answer.error.lines().count() >= 2, "{}", answer.error);
        assert!(answer.error.lines().all(|line| line.starts_with("configuration error: ")), "{}", answer.error);
    }

    assert!(!Path::new(&installation.path("data")).exists());
}

#[tokio::test]
async fn a_data_directory_that_cannot_be_written_is_a_bad_setting() {
    let installation = Installation::new();
    installation.file("data", "a file, not a directory");
    for command in [&["migrate-db"][..], &["domains", "records", "example.com"]] {
        let answer = installation.run(command).await;
        assert_eq!(answer.exit, Exit::BadSettings, "{command:?}");
        assert!(answer.error.contains("cannot be written"), "{}", answer.error);
    }
}

#[tokio::test]
async fn a_running_server_keeps_every_command_out() {
    let installation = Installation::new();
    let password = installation.file("password.txt", PASSWORD);
    let key = installation.file("ring.key", FIRST_KEY);
    let key_file = format!("--Secrets:KmsKeyFile={key}");
    let _server = DataDirectoryLock::acquire(Path::new(&installation.path("data"))).expect("nobody owns it");
    let commands: [(&[&str], &str); 5] = [
        (&["serve"], "Stop"),
        (&["migrate-db"], "Stop the server first"),
        (&["secrets", "rewrap", "--Secrets:KeyProtection=Kms", &key_file], "Stop the server first"),
        (&["admin", "create", "--user", "root", "--password-file", &password], "POST /api/v1/admin/users"),
        (&["domains", "records", "example.com"], "/records"),
    ];
    for (command, part) in commands {
        let answer = installation.run(command).await;
        assert_eq!(answer.exit, Exit::NotReady, "{command:?}");
        assert!(answer.error.contains(part), "{}", answer.error);
    }
}

#[tokio::test]
async fn a_database_can_be_prepared_before_the_first_start() {
    let installation = Installation::new();
    for _ in 0..2 {
        let answer = installation.run(&["migrate-db", "--History:Mode=StatsOnly"]).await;
        assert_eq!((answer.exit, answer.error.as_str()), (Exit::Success, ""));
        assert!(answer.output.contains("storage ready: backend Sqlite, history StatsOnly"), "{}", answer.output);
    }

    assert!(Path::new(&installation.path("data")).join("config.db").exists());
}

#[tokio::test]
async fn the_health_check_asks_the_running_server() {
    let installation = Installation::new();
    for (status, exit) in [(200, Exit::Success), (503, Exit::Failed)] {
        let server = LoopbackHttp::answering(http_response(status, "{}")).await;
        let port = format!("--Dashboard:HttpPort={}", server.address.port());
        assert_eq!(installation.run(&["--healthcheck", &port]).await.exit, exit);
        assert!(server.calls()[0].request_line.starts_with("GET /healthz "));
        drop(server);
        assert_eq!(installation.run(&["--healthcheck", &port]).await.exit, Exit::Failed);
    }
}

#[tokio::test]
async fn accounts_are_created_from_the_command_line() {
    let installation = Installation::new();
    let password = installation.file("password.txt", &format!("{PASSWORD}\n"));
    let storage = installation.storage().await;
    let tenant = Tenant {
        id: ids::new_id(),
        name: "Acme".to_owned(),
        slug: "acme".to_owned(),
        enabled: true,
        created_at: SystemClock.now(),
        store_attachments: false,
        external_id: None,
        quota_bytes: None,
    };
    storage.config.upsert_tenant(&tenant).await.expect("the tenant is saved");
    storage.close().await;
    let root = ["admin", "create", "--user", "root", "--password-file", &password];
    let created = installation.run(&root).await;
    assert_eq!((created.exit, created.output.trim()), (Exit::Success, "created admin 'root'"), "{}", created.error);
    let taken = installation.run(&root).await;
    assert_eq!((taken.exit, taken.error.trim()), (Exit::Failed, "The user name 'root' is already taken."));
    let of_tenant = installation.run(&[
        "admin",
        "create",
        "--user=t1",
        "--role=tenant",
        "--tenant=acme",
        "--password-file",
        &password,
    ]);
    let of_tenant = of_tenant.await;
    assert_eq!((of_tenant.exit, of_tenant.output.trim()), (Exit::Success, "created tenant 't1'"));
    let storage = installation.storage().await;
    let mut users = storage.config.dashboard_users().await.expect("the accounts are readable");
    users.sort_by(|left, right| left.user_name.cmp(&right.user_name));
    let roles: Vec<_> = users.iter().map(|user| (user.user_name.as_str(), user.role, user.tenant_id)).collect();
    assert_eq!(roles, [("root", DashboardRole::Admin, None), ("t1", DashboardRole::Tenant, Some(tenant.id))]);
    assert!(users.iter().all(|user| passwords::verify(PASSWORD, &user.password_hash)));
    storage.close().await;
}

#[tokio::test]
async fn an_account_that_cannot_be_made_says_what_is_missing() {
    let installation = Installation::new();
    let password = installation.file("password.txt", PASSWORD);
    let short = installation.file("short.txt", "short");
    let missing = installation.path("missing.txt");
    let cases: [(&[&str], &str); 8] = [
        (&[], "Usage: mta admin create"),
        (&["frobnicate"], "Usage: mta admin create"),
        (&["create", "--password-file", &password], "Needs --user"),
        (&["create", "--user", "root"], "Needs --user"),
        (&["create", "--user", "root", "--password-file", &missing], "Needs --user"),
        (&["create", "--user", "root", "--role", "owner", "--password-file", &password], "--role admin|tenant"),
        (&["create", "--user", "root", "--password-file", &short], "at least 10"),
        (&["create", "--user", "t1", "--role", "tenant", "--tenant", "nope", "--password-file", &password], "--tenant"),
    ];
    for (arguments, part) in cases {
        let answer = installation.run(&[&["admin"][..], arguments].concat()).await;
        assert_eq!(answer.exit, Exit::Usage, "{arguments:?}");
        assert!(answer.error.contains(part) && answer.output.is_empty(), "{arguments:?}: {}", answer.error);
    }
}

#[tokio::test]
async fn the_password_may_come_from_the_environment_but_a_user_name_may_not() {
    let installation = Installation::new();
    let run = |arguments: &[&str]| {
        let variables = [("MTA_ADMIN_PASSWORD", PASSWORD), ("USER", "leaked"), ("user", "leaked")];
        run(SettingInputs { environment: environment(&variables), ..installation.inputs(arguments) })
    };
    assert_eq!(run(&["admin", "create"]).await.exit, Exit::Usage);
    assert_eq!(run(&["admin", "create", "--user", "root"]).await.exit, Exit::Success);
}

#[tokio::test]
async fn records_prints_the_zone_file_of_a_domain() {
    let installation = with_domain().await;
    let answer = installation.run(&[&["domains", "records", "Example.COM"][..], &OF_THE_SERVER].concat()).await;
    assert_eq!((answer.exit, answer.error.as_str()), (Exit::Success, ""));
    let output = answer.output;
    assert!(output.starts_with("DNS records to create for example.com."), "{output}");
    for part in [
        "; DNS records for example.com",
        "._domainkey.example.com. 3600 IN TXT \"v=DKIM1; k=rsa; p=",
        "bounce.example.com. 3600 IN CNAME bounces.mail.test.",
        "; MX bounces.mail.test -> 10 mta.mail.test (published once by whoever runs EggMail, not in this zone)",
        "_dmarc.example.com. 3600 IN TXT \"v=DMARC1; p=none; rua=mailto:dmarc@example.com\"",
    ] {
        assert!(output.contains(part), "{part} is not in {output}");
    }
}

#[tokio::test]
async fn the_domain_may_come_before_or_after_the_options() {
    let installation = with_domain().await;
    let data_directory = installation.path("data");
    for arguments in [
        ["domains", "records", "--Sqlite:DataDirectory", &data_directory, "example.com"],
        ["domains", "records", "example.com", "--Sqlite:DataDirectory", &data_directory],
    ] {
        let answer = installation.run(&arguments).await;
        assert_eq!((answer.exit, answer.error.as_str()), (Exit::Success, ""));
        assert!(answer.output.contains("._domainkey.example.com. 3600 IN TXT"));
    }
}

#[tokio::test]
async fn settings_saved_in_the_dashboard_apply_to_the_records() {
    let installation = with_domain().await;
    let storage = installation.storage().await;
    let setting = Setting {
        key: "Domains:DmarcPolicy".to_owned(),
        tenant_id: None,
        value_json: "\"quarantine\"".to_owned(),
        updated_at: SystemClock.now(),
    };
    storage.config.set_setting(&setting).await.expect("the setting is saved");
    storage.close().await;
    let answer = installation.run(&["domains", "records", "example.com"]).await;
    assert_eq!(answer.exit, Exit::Success);
    assert!(answer.output.contains("v=DMARC1; p=quarantine; rua=mailto:dmarc@example.com"), "{}", answer.output);
}

#[tokio::test]
async fn a_domain_that_cannot_be_shown_says_why() {
    let installation = Installation::new();
    let usage = "Usage: mta domains records DOMAIN";
    let cases: [(&[&str], Exit, &str); 7] = [
        (&[], Exit::Usage, usage),
        (&["records"], Exit::Usage, usage),
        (&["frobnicate", "example.com"], Exit::Usage, usage),
        (&["records", "example.com", "second.example.com"], Exit::Usage, usage),
        (&["records", "not a domain"], Exit::Usage, "'not a domain' is not a valid domain name."),
        (&["records", "stranger.example"], Exit::Failed, "stranger.example is not registered."),
        (&["check", "stranger.example"], Exit::Failed, "Domains:Bootstrap"),
    ];
    for (arguments, exit, part) in cases {
        let answer = installation.run(&[&["domains"][..], arguments].concat()).await;
        assert_eq!((answer.exit, answer.output.as_str()), (exit, ""), "{arguments:?}");
        assert!(answer.error.contains(part), "{arguments:?}: {}", answer.error);
    }
}

#[tokio::test]
async fn check_shows_what_was_found_next_to_what_is_expected() {
    let installation = with_domain().await;
    let storage = installation.storage().await;
    let domain = storage.config.find_domain("example.com").await.expect("readable").expect("it is registered");
    let key = only(storage.config.dkim_keys(domain.id).await.expect("the keys are readable"));
    storage.close().await;
    let dns = StaticDns::default();
    let host = format!("{}._domainkey.example.com", key.selector);
    dns.txt(&host, &format!("v=DKIM1; k=rsa; p={}", key.public_key_base64))
        .cname("bounce.example.com", "bounces.mail.test")
        .txt("example.com", "v=spf1 include:other.test ~all");
    let answer = installation.check_domain(Arc::new(dns), "example.com").await;
    assert_eq!((answer.exit, answer.error.as_str()), (Exit::Success, ""), "{}", answer.output);
    assert_line(&answer.output, &["OK", "DKIM", "required", "TXT", &host]);
    assert_line(&answer.output, &["OK", "Return-path", "required", "CNAME", "bounce.example.com"]);
    assert_line(&answer.output, &["MISMATCH", "SPF", "recommended", "TXT", "example.com"]);
    assert_line(&answer.output, &["MISSING", "DMARC", "recommended"]);
    for part in [
        "          expected: v=spf1 a:mta.mail.test ~all\n          found:    v=spf1 include:other.test ~all\n",
        "          found:    (nothing)\n",
        "example.com: every required record is published",
    ] {
        assert!(answer.output.contains(part), "{part} is not in {}", answer.output);
    }
}

#[tokio::test]
async fn check_fails_when_a_required_record_is_missing() {
    let installation = with_domain().await;
    let answer = installation.check_domain(Arc::new(StaticDns::default()), "example.com").await;
    assert_eq!(answer.exit, Exit::Failed);
    assert_line(&answer.output, &["MISSING", "DKIM", "required"]);
    assert!(answer.output.contains("\nexample.com: DKIM record"), "{}", answer.output);
}

async fn with_clear_key_ring() -> Installation {
    let installation = Installation::new();
    let storage = installation.storage().await;
    let ring = SecretKeyRing::open(&storage.config, &KeyWrapper::Unprotected, &SystemClock).await;
    assert!(ring.is_ok());
    storage.close().await;
    installation
}

async fn stored_keys(installation: &Installation) -> Vec<EncryptionKey> {
    let storage = installation.storage().await;
    let keys = storage.config.encryption_keys().await.expect("the keys are readable");
    storage.close().await;
    keys
}

async fn rewrap(installation: &Installation, key_file: &str, more: &[&str]) -> Answer {
    let key_file = format!("--Secrets:KmsKeyFile={key_file}");
    installation.run(&[&["secrets", "rewrap", "--Secrets:KeyProtection=Kms", &key_file][..], more].concat()).await
}

#[tokio::test]
async fn a_key_ring_is_shown_before_it_is_changed() {
    let installation = with_clear_key_ring().await;
    let key = installation.file("ring.key", FIRST_KEY);
    let before = stored_keys(&installation).await;
    let shown = rewrap(&installation, &key, &[]).await;
    assert_eq!(shown.exit, Exit::Success, "{}", shown.error);
    assert!(shown.output.contains("1 key(s) in the ring: 0 already protected as configured, 1 to rewrap."));
    assert!(shown.output.contains("Nothing was changed."));
    assert_eq!(stored_keys(&installation).await, before);

    let applied = rewrap(&installation, &key, &["--apply"]).await;
    assert!(applied.output.contains("Rewrapped 1 key(s) under Secrets:KeyProtection=Kms."), "{}", applied.output);
    let after = stored_keys(&installation).await;
    assert_ne!(after, before);
    let again = rewrap(&installation, &key, &["--apply"]).await;
    assert_eq!(again.output.trim(), "1 key(s) in the ring: 1 already protected as configured, 0 to rewrap.");
    assert_eq!(stored_keys(&installation).await, after);
}

#[tokio::test]
async fn a_key_ring_moves_to_a_new_key_with_the_old_one() {
    let installation = with_clear_key_ring().await;
    let (first, second) = (installation.file("first.key", FIRST_KEY), installation.file("second.key", SECOND_KEY));
    assert_eq!(rewrap(&installation, &first, &["--apply"]).await.exit, Exit::Success);
    let refused = rewrap(&installation, &second, &["--apply"]).await;
    assert_eq!((refused.exit, refused.output.as_str()), (Exit::Failed, ""));
    assert!(refused.error.contains("--from-kms-key-file FILE"), "{}", refused.error);
    let wrong = installation.path("missing.key");
    let unreadable = rewrap(&installation, &second, &["--from-kms-key-file", &wrong]).await;
    assert_eq!(unreadable.exit, Exit::Usage);
    let moved = rewrap(&installation, &second, &["--apply", "--from-kms-key-file", &first]).await;
    assert_eq!(moved.exit, Exit::Success, "{}", moved.error);
    let back = rewrap(&installation, &first, &["--apply", &format!("--from-kms-key={SECOND_KEY}")]).await;
    assert_eq!(back.exit, Exit::Success, "{}", back.error);
}

#[tokio::test]
async fn a_key_ring_is_not_rewrapped_without_a_protection() {
    let installation = with_clear_key_ring().await;
    let unprotected = installation.run(&["secrets", "rewrap"]).await;
    assert_eq!(unprotected.exit, Exit::Usage);
    assert!(unprotected.error.starts_with("Secrets:KeyProtection is None"), "{}", unprotected.error);
    for arguments in [&["secrets"][..], &["secrets", "frobnicate"]] {
        let answer = installation.run(arguments).await;
        assert_eq!(answer.exit, Exit::Usage);
        assert!(answer.error.starts_with("Usage: mta secrets rewrap"), "{}", answer.error);
    }
}
