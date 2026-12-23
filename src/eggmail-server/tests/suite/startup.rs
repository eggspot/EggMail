use std::fs;
use std::sync::Arc;

use eggmail_core::LogLevel;
use eggmail_server::settings::LoadedSettings;
use eggmail_server::settings::layers::{BootstrapFile, SettingInputs};
use eggmail_server::settings::stored::stored_settings;
use eggmail_server::startup::data_directory::{DataDirectoryLock, LOCK_FILE_NAME, problem_of};
use eggmail_server::startup::gate::{self, StartDecision, StartMode};
use eggmail_server::startup::{advice, stored_layer};
use eggmail_storage::options::HistoryMode;
use eggmail_storage::records::{Setting, SwitchRole, SwitchStage, SwitchState};
use eggmail_storage::{StorageBackend, StorageEnvironment};
use eggmail_testkit::RecordedLog;
use uuid::Uuid;

use crate::settings_rig::{Deployment, valid};
use crate::stores::{START, TestStore, lines_of};

const SWITCH: Uuid = Uuid::from_u128(0x0195_0000_0000_7000_8000_0000_0000_5117);
const HOST_NAME: (&str, &str) = ("EGGMAIL_HOSTNAME", "mail.example.com");
const OF_THE_CONTAINER: (&str, &str) = ("HOSTNAME", "3f2a1b9c0d11");

fn advice_for(deployment: &Deployment) -> Vec<String> {
    let log = RecordedLog::default();
    advice::give(&deployment.load(), &log);
    lines_of(&log)
}

fn overridden(deployment: &Deployment) -> Option<String> {
    advice::overridden_host_name(&deployment.load().layers)
}

async fn save_setting(store: &TestStore, key: &str, value_json: &str, tenant_id: Option<Uuid>) {
    let setting = Setting { key: key.to_owned(), tenant_id, value_json: value_json.to_owned(), updated_at: START };
    store.config.set_setting(&setting).await.expect("the setting is saved");
}

async fn start_with(mut store: TestStore, arguments: &[&str]) -> (LoadedSettings, TestStore) {
    let mut arguments: Vec<_> = arguments.iter().map(|argument| (*argument).to_owned()).collect();
    arguments.push(format!("--Sqlite:DataDirectory={}", store.options.sqlite.data_directory.display()));
    if let Some(connection_string) = &store.options.postgres.owner_connection_string {
        arguments.push("--Storage:Backend=Postgres".to_owned());
        arguments.push(format!("--Storage:Postgres:OwnerConnectionString={connection_string}"));
        arguments.push(format!("--Storage:Postgres:RuntimeConnectionString={connection_string}"));
    }

    let inputs = SettingInputs { arguments, bootstrap_file: BootstrapFile::Ignored, ..SettingInputs::default() };
    let deployed = LoadedSettings::load(&inputs);
    assert!(deployed.is_valid(), "{:?}", deployed.problems);
    let environment = StorageEnvironment {
        clock: Arc::clone(&store.clock) as _,
        log: Arc::clone(&store.log) as _,
        ..StorageEnvironment::default()
    };
    let storage = Arc::into_inner(store.storage).expect("nothing else uses the storage");
    let started = stored_layer::apply(&inputs, deployed, storage, &environment).await;
    let (loaded, storage) = started.expect("the stored settings are applied");
    store.storage = Arc::new(storage);
    (loaded, store)
}

#[test]
fn a_name_the_container_runtime_made_up_is_no_choice() {
    let deployment = Deployment::new().with_environment(&[OF_THE_CONTAINER]);
    let advice = advice_for(&deployment);
    let warning = advice.iter().find(|line| line.contains("No host name is configured"));
    let warning = warning.unwrap_or_else(|| panic!("a warning is in {advice:?}"));
    assert!(warning.starts_with("Warning") && warning.contains("EGGMAIL_HOSTNAME"), "{warning}");
    assert!(warning.contains(OF_THE_CONTAINER.1), "{warning}");
}

#[test]
fn a_chosen_name_gives_no_host_name_advice() {
    let long_form = Deployment::new().with_environment(&[("Hostname", "mail.example.com")]);
    let in_a_file = Deployment::new().with_settings_file(r#"{ "Hostname": "mail.example.com" }"#);
    let on_the_command_line = Deployment::new().with_arguments(&["--Hostname=mail.example.com"]);
    let simple = Deployment::new().with_environment(&[HOST_NAME, OF_THE_CONTAINER]);
    for deployment in [long_form, in_a_file, on_the_command_line, simple] {
        assert!(advice::has_chosen_host_name(&deployment.load().layers));
        let advice = advice_for(&deployment);
        assert!(advice.iter().all(|line| !line.starts_with("Warning")), "{advice:?}");
    }
}

#[test]
fn a_different_name_in_another_place_is_pointed_out() {
    let named = || Deployment::new().with_environment(&[HOST_NAME]);
    let in_a_file = named().with_settings_file(r#"{ "Hostname": "old.example.com" }"#);
    let in_long_form = named().with_environment(&[("Hostname", "old.example.com")]);
    for deployment in [in_a_file, in_long_form] {
        let note = overridden(&deployment).expect("the other name is pointed out");
        assert!(note.contains("'mail.example.com'") && note.contains("'old.example.com'"), "{note}");
        assert!(advice_for(&deployment).contains(&format!("Warning startup: {note}")));
    }

    let same = named().with_settings_file(r#"{ "Hostname": "Mail.Example.com." }"#);
    let of_the_container = named().with_environment(&[OF_THE_CONTAINER]);
    let above = named().with_arguments(&["--Hostname=other.example.com"]);
    let alone = Deployment::new().with_environment(&[("Hostname", "old.example.com")]);
    for deployment in [named(), same, of_the_container, above, alone] {
        assert_eq!(overridden(&deployment), None);
    }
}

#[test]
fn a_greeting_name_that_receivers_distrust_is_pointed_out() {
    for (name, count) in [("mail.example.com", 0), ("mail_01.example.com", 1), ("mail", 1), ("my_mail", 2)] {
        assert_eq!(advice::greeting_name_warnings(name).len(), count, "{name}");
    }

    let greeting = ("Delivery__HeloName", "mail_01.example.com");
    let advice = advice_for(&Deployment::new().with_environment(&[HOST_NAME, greeting]));
    assert!(advice.iter().any(|line| line.contains("underscore")), "{advice:?}");
}

#[test]
fn sqlite_files_that_postgres_does_not_read_are_pointed_out() {
    let directory = tempfile::tempdir().expect("a temporary folder");
    let data_directory = directory.path().to_str().expect("the path is text");
    let postgres = [
        ("Storage:Backend", "Postgres"),
        ("Storage:Postgres:OwnerConnectionString", "Host=localhost;Username=mail;Database=mail"),
        ("Storage:Postgres:RuntimeConnectionString", "Host=localhost;Username=mail;Database=mail"),
        ("Sqlite:DataDirectory", data_directory),
    ];
    assert_eq!(advice::unused_sqlite_data(&valid(&postgres)), None);
    fs::write(directory.path().join("config.db"), []).expect("a file can be written");
    let warning = advice::unused_sqlite_data(&valid(&postgres)).expect("the files are pointed out");
    assert!(warning.contains("NOT used") && warning.contains("migrate-storage"), "{warning}");
    assert_eq!(advice::unused_sqlite_data(&valid(&[("Sqlite:DataDirectory", data_directory)])), None);
    fs::write(directory.path().join("bootstrap.json"), "{}").expect("a file can be written");
    assert_eq!(advice::unused_sqlite_data(&valid(&postgres)), None);
}

#[test]
fn a_certificate_that_stays_self_signed_is_mentioned() {
    let mentions = |variables: &[(&str, &str)]| {
        let advice = advice_for(&Deployment::new().with_environment(variables));
        advice.iter().any(|line| line.starts_with("Information") && line.contains("No ACME configured"))
    };
    assert!(mentions(&[HOST_NAME]));
    assert!(!mentions(&[HOST_NAME, ("EGGMAIL_ACME_EMAIL", "alias@example.com")]));
}

#[test]
fn a_data_directory_is_made_and_left_empty() {
    let directory = tempfile::tempdir().expect("a temporary folder");
    let data = directory.path().join("new").join("data");
    assert_eq!(problem_of(&data), None);
    assert_eq!(fs::read_dir(&data).expect("the directory exists").count(), 0);
    let file = directory.path().join("a-file");
    fs::write(&file, []).expect("a file can be written");
    let problem = problem_of(&file.join("data")).expect("a file holds no directory");
    assert!(problem.contains("named volume") && problem.contains("a-file"), "{problem}");
}

#[test]
fn a_data_directory_has_one_owner_at_a_time() {
    let directory = tempfile::tempdir().expect("a temporary folder");
    let owner = DataDirectoryLock::acquire(directory.path()).expect("nobody owns it");
    let refused = DataDirectoryLock::acquire(directory.path()).err().expect("it is owned").to_string();
    assert!(refused.contains("Another process") && refused.contains(LOCK_FILE_NAME), "{refused}");
    drop(owner);
    DataDirectoryLock::acquire(directory.path()).expect("it is free again");
}

#[test]
fn only_sqlite_needs_the_directory_lock() {
    let directory = tempfile::tempdir().expect("a temporary folder");
    let mut options = valid(&[]).storage;
    options.sqlite.data_directory = directory.path().join("data");
    assert!(DataDirectoryLock::for_storage(&options).expect("nobody owns it").is_some());
    options.backend = StorageBackend::Postgres;
    options.sqlite.data_directory = directory.path().join("untouched");
    assert!(DataDirectoryLock::for_storage(&options).expect("nothing to lock").is_none());
    assert!(!options.sqlite.data_directory.exists());
}

on_both_stores! {
    async fn stored_settings_reopen_the_storage_they_change(store) {
        save_setting(&store, "History:Mode", r#""StatsOnly""#, None).await;
        let (loaded, store) = start_with(store, &[]).await;
        assert_eq!(loaded.settings.storage.history.mode, HistoryMode::StatsOnly);
        assert_eq!(store.storage.options().history.mode, HistoryMode::StatsOnly);
        assert!(!loaded.is_locked("History:Mode"));
        assert!(store.logged().iter().any(|line| line.contains("reopening the storage")));
        assert!(store.config.settings(None).await.is_ok());
    }

    async fn the_command_line_wins_over_a_stored_setting(store) {
        save_setting(&store, "Retention:MetadataDays", "3", None).await;
        save_setting(&store, "Delivery:Relay:Address", r#""relay.example:587""#, None).await;
        let (loaded, _store) = start_with(store, &["--Retention:MetadataDays=9"]).await;
        assert_eq!(loaded.layers.value("Retention:MetadataDays"), Some("9"));
        assert!(loaded.is_locked("Retention:MetadataDays"));
        assert_eq!(loaded.settings.delivery.relay.address.as_deref(), Some("relay.example:587"));
    }

    async fn stored_settings_that_are_not_valid_are_ignored_with_a_warning(store) {
        save_setting(&store, "Content:RetentionDays", "400", None).await;
        save_setting(&store, "History:Mode", r#""StatsOnly""#, None).await;
        let (loaded, store) = start_with(store, &[]).await;
        assert_eq!(loaded.settings.storage.content.retention_days, 7);
        assert_eq!(loaded.settings.storage.history.mode, HistoryMode::Full);
        let warnings = store.log.at(LogLevel::Warning);
        assert!(warnings.iter().any(|entry| {
            entry.message.starts_with("ignoring stored settings:") && entry.message.contains("Content:RetentionDays")
        }));
    }

    async fn only_settings_of_the_whole_server_are_read(store) {
        let tenant = store.add_tenant("Acme", START, true).await;
        save_setting(&store, "Sending:PerHour", "5", Some(tenant.id)).await;
        save_setting(&store, "Sending:GlobalPerHour", "100", None).await;
        save_setting(&store, "Queue:MaxLifetimeDays", "3", None).await;
        save_setting(&store, "Webhooks:AllowedNetworks", r#"["10.0.0.0/8"]"#, None).await;
        save_setting(&store, "auth-throttle-key", r#""abc""#, None).await;
        save_setting(&store, "Tracking:Note", "null", None).await;
        let mut settings = stored_settings(&store.config).await.expect("the settings are readable");
        settings.sort();
        let expected = [("Queue:MaxLifetime", "3.00:00:00"), ("Sending:GlobalPerHour", "100")];
        assert_eq!(settings, expected.map(|(key, value)| (key.to_owned(), value.to_owned())));
    }

    async fn the_state_of_a_backend_switch_decides_what_a_start_may_do(store) {
        use SwitchRole::{Source, Target};
        let cases = [
            (Source, SwitchStage::Active, StartMode::Normal, None),
            (Target, SwitchStage::Active, StartMode::Normal, None),
            (Source, SwitchStage::Quiescing, StartMode::Restricted, Some("rollback")),
            (Source, SwitchStage::Draining, StartMode::Draining, Some("delivers what is queued")),
            (Source, SwitchStage::Fenced, StartMode::Fenced, Some("fenced source")),
            (Source, SwitchStage::Finalized, StartMode::Fenced, Some("finalized source")),
            (Target, SwitchStage::Importing, StartMode::Restricted, Some("neither accepts nor dispatches")),
            (Target, SwitchStage::Verified, StartMode::Restricted, Some("neither accepts nor dispatches")),
            (Target, SwitchStage::Fenced, StartMode::Restricted, Some("unexpected state")),
        ];
        assert_eq!(decide(&store).await, StartDecision::default());
        for (role, stage, mode, part) in cases {
            let state = SwitchState { switch_id: SWITCH, role, stage, updated_at: START, detail: None };
            store.transfer.set_state(&state).await.expect("the state is saved");
            let decision = decide(&store).await;
            assert_eq!((decision.mode, decision.has_activated_target), (mode, false), "{role:?} {stage:?}");
            assert_eq!(decision.switch, Some(state));
            match (part, decision.banner) {
                (None, None) => {}
                (Some(part), Some(banner)) => {
                    assert!(banner.contains(part) && banner.contains(&SWITCH.to_string()), "{banner}");
                    assert!(store.log.at(LogLevel::Warning).iter().any(|entry| entry.message == banner));
                }
                (part, banner) => panic!("{role:?} {stage:?}: {part:?} is expected, not {banner:?}"),
            }
        }
    }

    async fn a_confirmed_target_is_activated_by_its_next_start(store) {
        let state = SwitchState {
            switch_id: SWITCH,
            role: SwitchRole::Target,
            stage: SwitchStage::Confirmed,
            updated_at: START,
            detail: None,
        };
        store.transfer.set_state(&state).await.expect("the state is saved");
        let first = decide(&store).await;
        assert_eq!((first.mode, first.banner.as_deref(), first.has_activated_target), (StartMode::Normal, None, true));
        assert_eq!(first.switch.map(|state| state.stage), Some(SwitchStage::Active));
        let second = decide(&store).await;
        assert_eq!((second.mode, second.has_activated_target), (StartMode::Normal, false));
    }
}

async fn decide(store: &TestStore) -> StartDecision {
    gate::decide(&store.transfer, &*store.clock, &*store.log).await.expect("the state is readable")
}

#[test]
fn a_start_mode_says_what_it_allows() {
    let allowed = [StartMode::Normal, StartMode::Draining, StartMode::Restricted, StartMode::Fenced]
        .map(|mode| (mode.name(), mode.accepts_mail(), mode.delivers_mail()));
    let expected =
        [("Normal", true, true), ("Draining", false, true), ("Restricted", false, false), ("Fenced", false, false)];
    assert_eq!(allowed, expected);
}
