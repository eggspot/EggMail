use std::path::Path;
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use eggmail_core::clock::{Clock as _, SystemClock};
use eggmail_core::{MessageTracer, NullLog, SecretProtector as _, SecretPurpose, ids};
use eggmail_server::commands::Exit;
use eggmail_server::secrets::key_ring::SecretKeyRing;
use eggmail_server::secrets::key_wrapping::KeyWrapper;
use eggmail_server::settings::layers::{BootstrapFile, SettingInputs};
use eggmail_server::settings::{LoadedSettings, Settings};
use eggmail_server::startup::data_directory::DataDirectoryLock;
use eggmail_server::startup::gate;
use eggmail_server::submission::{Submission, Submitter};
use eggmail_server::switching::pointer_file::PointerFile;
use eggmail_storage::records::{ClaimedDelivery, DkimKey, DomainStatus, MessageSource, Setting, SwitchStage, Tenant};
use eggmail_storage::{Storage, StorageEnvironment};
use serde_json::{Value, json};
use tempfile::TempDir;

use crate::commands::{Answer, run};
use crate::intake_rig::{accepted, address, domain_of, submission_options};
use crate::settings_rig::{environment, valid};
use crate::stores::{MINUTE, only};

const PASSPHRASE: &str = "correct horse battery staple";
const PRIVATE_KEY: &[u8] = b"dkim-private-key";

struct Move {
    directory: TempDir,
}

impl Move {
    async fn prepare(settings: Value) -> Self {
        let this = Self { directory: tempfile::tempdir().expect("a temporary folder") };
        this.write("passphrase.txt", &format!("{PASSPHRASE}\n"));
        let mut pointer = settings;
        pointer["Sqlite"] = json!({ "DataDirectory": this.path("source") });
        this.write("bootstrap.json", &pointer.to_string());
        this
    }

    async fn with_mail() -> Self {
        let this = Self::prepare(json!({})).await;
        this.fill_source(&valid(&[]), 3).await;
        this
    }

    fn path(&self, name: &str) -> String {
        self.directory.path().join(name).to_str().expect("the path is text").to_owned()
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.directory.path().join(name), content).expect("a file can be written");
    }

    async fn open(&self, name: &str) -> Storage {
        let options = valid(&[("Sqlite:DataDirectory", &self.path(name))]).storage;
        Storage::open(options, StorageEnvironment::default()).await.expect("the store opens")
    }

    async fn fill_source(&self, settings: &Settings, messages: usize) {
        let storage = Arc::new(self.open("source").await);
        let now = SystemClock.now();
        let tenant = Tenant {
            id: ids::new_id(),
            name: "Acme".to_owned(),
            slug: "acme".to_owned(),
            enabled: true,
            created_at: now,
            store_attachments: false,
            external_id: None,
            quota_bytes: None,
            policy_json: None,
            sending_address_id: None,
        };
        storage.config.upsert_tenant(&tenant).await.expect("the tenant is saved");
        let domain = domain_of(&tenant, "example.com", DomainStatus::Verified);
        storage.config.upsert_domain(&domain).await.expect("the domain is saved");
        let secrets = ring_of(&storage, settings).await.expect("the key ring opens");
        let key = DkimKey {
            id: ids::new_id(),
            domain_id: domain.id,
            selector: "egg1".to_owned(),
            private_key_protected: secrets.protect(PRIVATE_KEY, SecretPurpose::DkimKey).expect("it is sealed"),
            public_key_base64: "PUB".to_owned(),
            created_at: now,
            active: true,
            retired_at: None,
        };
        storage.config.add_dkim_key(&key).await.expect("the key is saved");
        let submitter = Submitter::new(
            Arc::clone(&storage),
            Arc::new(SystemClock),
            MessageTracer::disabled(),
            Arc::default(),
            Arc::default(),
            submission_options(),
        );
        for number in 0..messages {
            let submission = Submission {
                message_id: None,
                tenant: &tenant,
                source: MessageSource::Api,
                envelope_from: address("a@example.com"),
                recipients: vec![address(&format!("r{number}@example.org"))],
                message: format!("From: a@example.com\r\nSubject: {number}\r\n\r\nbody\r\n").into_bytes().into(),
                received_header: b"Received: from test; Mon, 12 Oct 2026 08:00:00 +0000\r\n",
                remote_address: None,
                authenticated: None,
                idempotency: None,
                store_attachments: None,
                tags: Vec::new(),
            };
            accepted(submitter.submit(submission).await);
        }

        storage.close().await;
    }

    async fn run(&self, step: &str, options: &[&str]) -> Answer {
        let (target, bootstrap) = (self.path("target"), self.path("bootstrap.json"));
        let to_target = ["--to", "sqlite", "--target-dir", &target, "--bootstrap-file", &bootstrap];
        run_with(&[&["migrate-storage", step][..], &to_target, options].concat()).await
    }

    async fn run_on_bundle(&self, step: &str, options: &[&str]) -> Answer {
        let (bundle, passphrase) = (self.path("bundle"), self.path("passphrase.txt"));
        let on_bundle = ["--bundle", &bundle, "--passphrase-file", &passphrase];
        self.run(step, &[&on_bundle[..], options].concat()).await
    }

    async fn activate(&self) {
        let export = self.run_on_bundle("export", &["--quiesce", "--accept-unprotected-keys"]).await;
        succeeds(&export, "The source is fenced and untouched");
        succeeds(&self.run_on_bundle("import", &["--accept-unprotected-keys"]).await, "Next: 'verify'");
        succeeds(&self.run_on_bundle("verify", &[]).await, "Verified. Next: 'confirm'");
        succeeds(&self.run("confirm", &[]).await, "Confirmed.");
        succeeds(&self.run("activate", &[]).await, "bootstrap file");
    }

    fn pointer(&self) -> Value {
        let text = std::fs::read(self.path("bootstrap.json")).expect("the bootstrap file exists");
        serde_json::from_slice(&text).expect("it holds JSON")
    }

    fn settings(&self) -> Settings {
        let bootstrap_file = BootstrapFile::At(self.path("bootstrap.json").into());
        let loaded = LoadedSettings::load(&SettingInputs { bootstrap_file, ..SettingInputs::default() });
        assert!(loaded.is_valid(), "{:?}", loaded.problems);
        *loaded.settings
    }

    async fn stage_of(&self, name: &str) -> Option<SwitchStage> {
        let storage = self.open(name).await;
        let state = storage.transfer.state().await.expect("the state is readable");
        storage.close().await;
        state.map(|state| state.stage)
    }
}

async fn ring_of(storage: &Storage, settings: &Settings) -> Result<SecretKeyRing, String> {
    let wrapper = KeyWrapper::of_settings(&settings.secrets)?;
    SecretKeyRing::open(&storage.config, &wrapper, &SystemClock).await.map_err(|error| error.to_string())
}

async fn dkim_key_of(storage: &Storage, settings: &Settings) -> Result<Vec<u8>, String> {
    let secrets = ring_of(storage, settings).await?;
    let domain = only(storage.config.domains(None).await.expect("the domains are readable"));
    let key = only(storage.config.dkim_keys(domain.id).await.expect("the keys are readable"));
    secrets.unprotect(&key.private_key_protected, SecretPurpose::DkimKey).map_err(|error| error.to_string())
}

async fn claim(storage: &Storage) -> Vec<ClaimedDelivery> {
    storage.queue.claim("test", 10, SystemClock.now() + MINUTE, MINUTE).await.expect("the queue is readable")
}

async fn run_with(arguments: &[&str]) -> Answer {
    run(SettingInputs {
        arguments: arguments.iter().map(|argument| (*argument).to_owned()).collect(),
        environment: environment(&[("BUNDLE_PASSPHRASE", PASSPHRASE), ("EMPTY_PASSPHRASE", "")]),
        ..SettingInputs::default()
    })
    .await
}

#[track_caller]
fn succeeds(answer: &Answer, part: &str) {
    assert_eq!((answer.exit, answer.error.as_str()), (Exit::Success, ""), "{}", answer.output);
    assert!(answer.output.contains(part), "{}", answer.output);
}

#[track_caller]
fn is_refused(answer: &Answer, exit: Exit, part: &str) {
    assert_eq!(answer.exit, exit, "{}{}", answer.output, answer.error);
    assert!(answer.error.contains(part), "{}", answer.error);
}

#[tokio::test]
async fn the_whole_move_runs_from_the_command_line() {
    let this = Move::with_mail().await;
    let bundle = this.path("bundle");
    let unacknowledged = this.run("preflight", &["--bundle", &bundle]).await;
    assert_eq!(unacknowledged.exit, Exit::Refused);
    assert!(unacknowledged.output.contains("[ERROR  ] key-protection"), "{}", unacknowledged.output);

    let options = ["--bundle", &bundle, "--quiesce", "--dry-run", "--accept-unprotected-keys"];
    let dry_run = this.run("export", &options).await;
    succeeds(&dry_run, "Dry run: nothing was changed. A real run would quiesce the source");
    assert!(!Path::new(&bundle).exists());
    assert_eq!(this.stage_of("source").await, None);

    this.activate().await;
    assert!(Path::new(&bundle).join("manifest.json").exists());
    assert_eq!(this.pointer()["Sqlite"]["DataDirectory"], this.path("target"));
    let status = this.run("status", &[]).await;
    succeeds(&status, "Source: Fenced");
    assert!(status.output.contains("Target: Confirmed"), "{}", status.output);

    let settings = this.settings();
    let started = Storage::open(settings.storage.clone(), StorageEnvironment::default()).await;
    let started = started.expect("the target opens");
    let start = gate::decide(&started.transfer, &SystemClock, &NullLog).await.expect("the gate decides");
    assert!(start.has_activated_target);
    assert_eq!(claim(&started).await.len(), 3);
    assert_eq!(dkim_key_of(&started, &settings).await, Ok(PRIVATE_KEY.to_vec()));
    started.close().await;

    succeeds(&this.run("finalize", &["--delete-bundle"]).await, "Finalized.");
    assert!(!Path::new(&bundle).exists());
    assert!(PointerFile::new(this.path("bootstrap.json").into()).before_activation().is_none());
    assert_eq!(this.stage_of("source").await, Some(SwitchStage::Finalized));
}

#[tokio::test]
async fn a_move_is_called_off_before_the_target_started() {
    let this = Move::with_mail().await;
    this.activate().await;
    succeeds(&this.run("rollback", &[]).await, "Rolled back.");
    assert_eq!(this.pointer()["Sqlite"]["DataDirectory"], this.path("source"));
    let source = this.open("source").await;
    assert!(!source.transfer.gate().is_closed());
    assert_eq!(claim(&source).await.len(), 3);
    source.close().await;
}

#[tokio::test]
async fn settings_chosen_in_the_dashboard_move_with_the_data() {
    let this = Move::with_mail().await;
    let source = this.open("source").await;
    let setting = Setting {
        key: "History:Mode".to_owned(),
        tenant_id: None,
        value_json: "\"StatsOnly\"".to_owned(),
        updated_at: SystemClock.now(),
    };
    source.config.set_setting(&setting).await.expect("the setting is saved");
    source.close().await;
    this.activate().await;
    assert_eq!(this.pointer()["History"], Value::Null);
    let target = this.open("target").await;
    let stored = target.config.settings(None).await.expect("the settings are readable");
    assert_eq!(only(stored).value_json, "\"StatsOnly\"");
    target.close().await;
}

#[tokio::test]
async fn the_passphrase_never_comes_from_the_command_line() {
    let this = Move::with_mail().await;
    let bundle = this.path("bundle");
    for given in [&["--passphrase", "hunter2hunter2"][..], &["--passphrase=hunter2hunter2"]] {
        let answer = this.run("export", &[&["--bundle", &bundle][..], given].concat()).await;
        is_refused(&answer, Exit::Usage, "never accepted on the command line");
        assert!(!answer.error.contains("hunter2"), "{}", answer.error);
    }

    this.write("empty.txt", "\n");
    let (missing, empty) = (this.path("missing.txt"), this.path("empty.txt"));
    let sources: [(&[&str], &str); 5] = [
        (&[], "EGGMAIL_BUNDLE_PASSPHRASE"),
        (&["--passphrase-env", "NOT_SET"], "variable NOT_SET"),
        (&["--passphrase-env", "EMPTY_PASSPHRASE"], "variable EMPTY_PASSPHRASE"),
        (&["--passphrase-file", &missing], "does not exist"),
        (&["--passphrase-file", &empty], "is empty"),
    ];
    for (source, part) in sources {
        for step in ["export", "import", "verify"] {
            let answer = this.run(step, &[&["--bundle", &bundle][..], source].concat()).await;
            is_refused(&answer, Exit::Usage, part);
        }
    }

    assert!(!Path::new(&bundle).exists());
    assert_eq!(this.stage_of("source").await, None);
    let from_environment = ["--bundle", &bundle, "--quiesce", "--accept-unprotected-keys", "--passphrase-env"];
    let export = this.run("export", &[&from_environment[..], &["BUNDLE_PASSPHRASE"]].concat()).await;
    succeeds(&export, "Exported");
    succeeds(&this.run_on_bundle("import", &["--accept-unprotected-keys"]).await, "Imported");
}

#[tokio::test]
async fn a_directory_that_a_server_uses_is_left_alone() {
    let this = Move::with_mail().await;
    for name in ["source", "target"] {
        let _server = DataDirectoryLock::acquire(Path::new(&this.path(name))).expect("nobody owns it");
        let answer = this.run_on_bundle("export", &["--quiesce", "--accept-unprotected-keys"]).await;
        is_refused(&answer, Exit::NotReady, "Stop the server first.");
    }

    assert_eq!(this.stage_of("source").await, None);
}

#[tokio::test]
async fn a_drain_waits_for_the_server_and_a_changed_bundle_is_noticed() {
    let this = Move::with_mail().await;
    let drain = this.run_on_bundle("export", &["--drain", "--wait", "1", "--accept-unprotected-keys"]).await;
    assert_eq!(drain.exit, Exit::NotReady, "{}{}", drain.output, drain.error);
    assert!(drain.output.contains("The source is draining"), "{}", drain.output);
    assert!(!Path::new(&this.path("bundle")).exists());
    assert_eq!(this.stage_of("source").await, Some(SwitchStage::Draining));

    succeeds(&this.run("rollback", &["--source-only"]).await, "Rolled back.");
    let export = this.run_on_bundle("export", &["--quiesce", "--accept-unprotected-keys"]).await;
    succeeds(&export, "Exported");
    let chunk = Path::new(&this.path("bundle")).join("config").join("tenant.00001.ndjson");
    let mut content = std::fs::read(&chunk).expect("the tenants are in the bundle");
    content.push(b' ');
    std::fs::write(&chunk, content).expect("the bundle can be changed");
    let import = this.run_on_bundle("import", &["--accept-unprotected-keys"]).await;
    is_refused(&import, Exit::DamagedBundle, "differs from the manifest");
}

#[tokio::test]
async fn a_command_that_is_not_understood_changes_nothing() {
    let this = Move::with_mail().await;
    let cases: [(&[&str], &str); 13] = [
        (&[], "A subcommand is needed"),
        (&["bogus"], "Unknown subcommand 'bogus'"),
        (&["export", "import"], "Unexpected argument 'import'"),
        (&["export", "--nonsense"], "Unknown option '--nonsense'"),
        (&["export", "--to", "mysql", "--bundle", "b"], "not 'mysql'"),
        (&["export", "--to"], "--to needs a value"),
        (&["export", "--bundle", "--drain"], "--bundle needs a value"),
        (&["export"], "--bundle <directory> is required"),
        (&["export", "--bundle", "b", "--drain", "--quiesce"], "not both"),
        (&["export", "--bundle", "b", "--wait", "soon"], "--wait must be a number of seconds"),
        (&["export", "--bundle", "b", "--quiesce-timeout=0"], "at least 1 second"),
        (&["activate"], "'activate' needs --to"),
        (&["rollback"], "'rollback' needs --to"),
    ];
    for (arguments, part) in cases {
        let answer = run_with(&[&["migrate-storage"][..], arguments].concat()).await;
        is_refused(&answer, Exit::Usage, part);
        assert!(answer.error.contains("mta migrate-storage --help"), "{}", answer.error);
        assert_eq!(answer.output, "");
    }

    succeeds(&run_with(&["migrate-storage", "--help"]).await, "Usage: mta migrate-storage <subcommand>");
    let wrong_target = this.run("status", &["--SwitchTarget:History:Mode=Sometimes"]).await;
    is_refused(&wrong_target, Exit::BadSettings, "target configuration error: ");
    let wrong_setting = this.run("status", &["--History:Mode=Sometimes"]).await;
    is_refused(&wrong_setting, Exit::BadSettings, "configuration error: ");
    assert_eq!(this.stage_of("source").await, None);
}

#[tokio::test]
async fn the_target_is_opened_by_its_own_key_only() {
    let key_file = |this: &Move, name: &str, fill: u8| {
        this.write(name, &STANDARD.encode([fill; 32]));
        this.path(name)
    };
    let this = Move::prepare(json!({})).await;
    let (source_key, target_key) = (key_file(&this, "source.key", 1), key_file(&this, "target.key", 2));
    let protected_by = |key: &str| valid(&[("Secrets:KeyProtection", "Kms"), ("Secrets:KmsKeyFile", key)]);
    let pointer = json!({
        "Sqlite": { "DataDirectory": this.path("source") },
        "Secrets": { "KeyProtection": "Kms", "KmsKeyFile": source_key },
        "SwitchTarget": { "Secrets": { "KeyProtection": "Kms", "KmsKeyFile": target_key } },
    });
    this.write("bootstrap.json", &pointer.to_string());
    this.fill_source(&protected_by(&source_key), 0).await;
    succeeds(&this.run_on_bundle("export", &["--quiesce"]).await, "Exported");
    succeeds(&this.run_on_bundle("import", &[]).await, "Imported");
    succeeds(&this.run_on_bundle("verify", &[]).await, "secrets ok");
    succeeds(&this.run("confirm", &[]).await, "Confirmed.");
    succeeds(&this.run("activate", &[]).await, "bootstrap file");

    let target = this.open("target").await;
    assert_eq!(dkim_key_of(&target, &this.settings()).await, Ok(PRIVATE_KEY.to_vec()));
    assert_eq!(dkim_key_of(&target, &protected_by(&target_key)).await, Ok(PRIVATE_KEY.to_vec()));
    let refused = dkim_key_of(&target, &protected_by(&source_key)).await.expect_err("it is the wrong key");
    assert!(refused.contains("Configure the original key"), "{refused}");
    target.close().await;
}

#[tokio::test]
async fn a_protected_source_moves_to_an_unprotected_target_only_when_told_so() {
    let this = Move::prepare(json!({})).await;
    this.write("source.key", &STANDARD.encode([1; 32]));
    let source_key = this.path("source.key");
    let pointer = json!({
        "Sqlite": { "DataDirectory": this.path("source") },
        "Secrets": { "KeyProtection": "Kms", "KmsKeyFile": source_key },
        "SwitchTarget": { "Secrets": { "KeyProtection": "None" } },
    });
    this.write("bootstrap.json", &pointer.to_string());
    let protected = valid(&[("Secrets:KeyProtection", "Kms"), ("Secrets:KmsKeyFile", &source_key)]);
    this.fill_source(&protected, 0).await;
    let refused = this.run_on_bundle("export", &["--quiesce"]).await;
    assert_eq!(refused.exit, Exit::Refused, "{}{}", refused.output, refused.error);
    assert!(refused.output.contains("key-protection"), "{}", refused.output);
    assert_eq!(this.stage_of("source").await, None);

    let acknowledged = ["--quiesce", "--accept-unprotected-keys"];
    succeeds(&this.run_on_bundle("export", &acknowledged).await, "Exported");
    succeeds(&this.run_on_bundle("import", &["--accept-unprotected-keys"]).await, "Imported");
    let target = this.open("target").await;
    assert_eq!(dkim_key_of(&target, &valid(&[])).await, Ok(PRIVATE_KEY.to_vec()));
    target.close().await;
}
