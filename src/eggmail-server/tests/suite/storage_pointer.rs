use std::path::{Path, PathBuf};

use eggmail_core::ids;
use eggmail_server::settings::layers::{BOOTSTRAP_FILE_NAME, BootstrapFile};
use eggmail_server::switching::pointer::StoragePointer;
use eggmail_server::switching::pointer_file::PointerFile;
use eggmail_storage::options::{HistoryMode, StorageBackend, StorageOptions};
use eggmail_storage_portability::{Activation, ActivationRequest, SwitchActivator as _};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::settings_rig::Deployment;

const CONNECTION: &str = "Host=db;Database=egg;Password=hunter2";

fn postgres() -> StorageOptions {
    let mut options = StorageOptions { backend: StorageBackend::Postgres, ..StorageOptions::default() };
    options.postgres.runtime_connection_string = Some(CONNECTION.to_owned());
    options
}

fn sqlite(directory: impl AsRef<Path>) -> StorageOptions {
    let mut options = StorageOptions::default();
    options.sqlite.data_directory = directory.as_ref().to_path_buf();
    options
}

fn bootstrap_file(deployment: &Deployment) -> PathBuf {
    deployment.directory().join(BOOTSTRAP_FILE_NAME)
}

fn pointer_of(deployment: &Deployment) -> StoragePointer {
    StoragePointer::new(deployment.load().layers, bootstrap_file(deployment))
}

fn activate(pointer: &StoragePointer, switch_id: Uuid, source: &StorageOptions, target: &StorageOptions) -> Activation {
    pointer.activate(ActivationRequest { switch_id, source, target }).expect("the pointer moves")
}

fn written(deployment: &Deployment) -> Value {
    let text = std::fs::read(bootstrap_file(deployment)).expect("the bootstrap file exists");
    serde_json::from_slice(&text).expect("the bootstrap file holds JSON")
}

fn patch_of(activation: &Activation) -> &str {
    activation.patch().expect("the deployment holds the pointer")
}

fn names_in(directory: &Path) -> Vec<String> {
    let files = std::fs::read_dir(directory).expect("the folder is readable");
    let mut names: Vec<_> =
        files.map(|file| file.expect("a file").file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

#[test]
fn the_bootstrap_file_points_at_the_target_and_the_old_one_is_kept() {
    let content = r#"{ "Sqlite": { "DataDirectory": "/data" }, "Hostname": "mx.example.org" }"#;
    let deployment = Deployment::new().with_bootstrap_file(content);
    let (pointer, id) = (pointer_of(&deployment), ids::new_id());
    assert!(!pointer.is_held_by_deployment(&postgres()));
    let activation = activate(&pointer, id, &sqlite("/data"), &postgres());
    assert_eq!(activation.patch(), None);
    assert!(!activation.summary().contains("hunter2"), "{}", activation.summary());
    let expected = json!({
        "Sqlite": { "DataDirectory": "/data" },
        "Hostname": "mx.example.org",
        "Storage": { "Backend": "Postgres", "Postgres": { "RuntimeConnectionString": CONNECTION } },
        "History": { "Mode": "Full" },
    });
    assert_eq!(written(&deployment), expected);
    assert_eq!(deployment.settings().storage.backend, StorageBackend::Postgres);

    let file = PointerFile::new(bootstrap_file(&deployment));
    let Some(BootstrapFile::At(kept)) = file.before_activation() else {
        panic!("the old file is kept");
    };
    assert_eq!(std::fs::read_to_string(kept).expect("it is readable"), content);
    pointer.restore(id).expect("the old file comes back");
    assert_eq!(std::fs::read_to_string(bootstrap_file(&deployment)).expect("it is readable"), content);
    assert!(file.before_activation().is_none());
    assert_eq!(names_in(deployment.directory()), [BOOTSTRAP_FILE_NAME]);
}

#[test]
fn a_file_that_was_not_there_is_removed_again() {
    let deployment = Deployment::new();
    let (pointer, id) = (pointer_of(&deployment), ids::new_id());
    let target = sqlite(deployment.directory().join("new"));
    for _ in 0..2 {
        activate(&pointer, id, &sqlite("/data"), &target);
        let file = PointerFile::new(bootstrap_file(&deployment));
        assert!(matches!(file.before_activation(), Some(BootstrapFile::Ignored)));
    }

    pointer.restore(id).expect("the file goes away");
    assert!(names_in(deployment.directory()).is_empty());
}

#[test]
fn activating_again_keeps_the_first_file() {
    let content = r#"{ "Sqlite": { "DataDirectory": "/data" } }"#;
    let deployment = Deployment::new().with_bootstrap_file(content);
    let (pointer, id) = (pointer_of(&deployment), ids::new_id());
    for _ in 0..2 {
        activate(&pointer, id, &sqlite("/data"), &postgres());
    }

    pointer.restore(id).expect("the old file comes back");
    assert_eq!(std::fs::read_to_string(bootstrap_file(&deployment)).expect("it is readable"), content);
}

#[test]
fn keys_are_replaced_however_they_are_spelled() {
    let deployment = Deployment::new()
        .with_bootstrap_file(r#"{ "storage:backend": "Sqlite", "STORAGE": { "backend": "Sqlite", "Other": 1 } }"#);
    let pointer = StoragePointer::new(Deployment::new().load().layers, bootstrap_file(&deployment));
    activate(&pointer, ids::new_id(), &sqlite("/data"), &postgres());
    let expected = json!({
        "STORAGE": { "Other": 1, "Backend": "Postgres", "Postgres": { "RuntimeConnectionString": CONNECTION } },
        "History": { "Mode": "Full" },
    });
    assert_eq!(written(&deployment), expected);
}

#[test]
fn a_file_that_is_not_json_is_left_alone() {
    let deployment = Deployment::new().with_bootstrap_file("{ broken");
    let pointer = StoragePointer::new(Deployment::new().load().layers, bootstrap_file(&deployment));
    let (source, target) = (sqlite("/data"), postgres());
    let request = ActivationRequest { switch_id: ids::new_id(), source: &source, target: &target };
    let error = pointer.activate(request).expect_err("the file is not understood");
    assert!(error.to_string().contains("does not hold a JSON object"), "{error}");
    assert_eq!(names_in(deployment.directory()), [BOOTSTRAP_FILE_NAME]);
}

#[test]
fn a_pointer_of_the_deployment_becomes_a_patch_without_secrets() {
    let deployment = Deployment::new().with_arguments(&["--Storage:Backend=Sqlite", "--Sqlite:DataDirectory=/data"]);
    let pointer = pointer_of(&deployment);
    assert!(pointer.is_held_by_deployment(&postgres()));
    let mut source = sqlite("/data");
    source.retention.metadata_days = 14;
    let activation = activate(&pointer, ids::new_id(), &source, &postgres());
    let patch = patch_of(&activation);
    for part in [
        "Storage__Backend=Postgres",
        "was: Sqlite",
        "Storage__Postgres__RuntimeConnectionString",
        "secretKeyRef",
        "kubectl patch configmap eggmail-config",
        "key 'runtime-connection-string' in Secret 'eggmail-postgres'",
        "sets under env: wins",
        "docker-compose.override.yml",
        "Retention__MetadataDays=14",
    ] {
        assert!(patch.contains(part), "{part} is not in {patch}");
    }

    assert!(!patch.contains("hunter2") && !patch.contains("Host=db"), "{patch}");
    assert!(activation.summary().contains("the command line"), "{}", activation.summary());
    assert!(names_in(deployment.directory()).is_empty());
}

#[test]
fn settings_that_are_not_the_defaults_move_along() {
    let deployment = Deployment::new();
    let mut source = sqlite("/data");
    source.retention.metadata_days = 14;
    source.history.mode = HistoryMode::StatsOnly;
    activate(&pointer_of(&deployment), ids::new_id(), &source, &postgres());
    let written = written(&deployment);
    assert_eq!(written["Retention"], json!({ "MetadataDays": "14" }));
    assert_eq!((&written["History"]["Mode"], &written["Stats"]), (&json!("Full"), &Value::Null));
}

#[test]
fn settings_chosen_in_the_dashboard_stay_there() {
    let deployment =
        Deployment::new().with_stored_settings(&[("Retention:MetadataDays", "14"), ("History:Mode", "StatsOnly")]);
    let mut source = deployment.settings().storage;
    source.sqlite.data_directory = "/data".into();
    let mut target = postgres();
    target.history.mode = HistoryMode::StatsOnly;
    let pointer = pointer_of(&deployment);
    activate(&pointer, ids::new_id(), &source, &target);
    let file = written(&deployment);
    assert_eq!((&file["Retention"], &file["History"]), (&Value::Null, &Value::Null));

    target.history.mode = HistoryMode::Full;
    activate(&pointer, ids::new_id(), &source, &target);
    assert_eq!(written(&deployment)["History"], json!({ "Mode": "Full" }));
}

#[test]
fn the_key_protection_of_the_target_moves_with_the_pointer() {
    let target_secrets = r#"{ "SwitchTarget": { "Secrets": { "KeyProtection": "Kms", "KmsKeyFile": "/keys/new" } } }"#;
    let deployment = Deployment::new().with_bootstrap_file(target_secrets);
    activate(&pointer_of(&deployment), ids::new_id(), &sqlite("/data"), &postgres());
    let expected = json!({ "KeyProtection": "Kms", "KmsKeyFile": "/keys/new" });
    assert_eq!(written(&deployment)["Secrets"], expected);

    let key = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=";
    let inline = format!("--SwitchTarget:Secrets:KmsKey={key}");
    let deployment = Deployment::new().with_arguments(&["--Storage:Backend=Sqlite", &inline]);
    let activation = activate(&pointer_of(&deployment), ids::new_id(), &sqlite("/data"), &postgres());
    let patch = patch_of(&activation);
    assert!(patch.contains("Secrets__KmsKey") && !patch.contains(key), "{patch}");
}

#[test]
fn the_traces_of_a_finished_switch_are_forgotten() {
    let deployment = Deployment::new().with_bootstrap_file("{}");
    let (pointer, id) = (pointer_of(&deployment), ids::new_id());
    activate(&pointer, id, &sqlite("/data"), &postgres());
    pointer.forget(ids::new_id()).expect("another switch left nothing");
    let file = PointerFile::new(bootstrap_file(&deployment));
    assert!(file.before_activation().is_some());
    pointer.forget(id).expect("the kept file goes away");
    assert!(file.before_activation().is_none());
    assert_eq!(names_in(deployment.directory()), [BOOTSTRAP_FILE_NAME]);
}
