use eggmail_server::settings::LoadedSettings;
use eggmail_server::settings::secrets::KeyProtection;
use eggmail_server::storage_switch::{SwitchError, SwitchTarget};
use eggmail_server::switching::target::{
    backend_of_name, secret_settings_of_target, settings_of_former_source, settings_of_request, settings_of_target,
};
use eggmail_storage::StorageBackend;
use eggmail_storage::connection_string::ConnectionString;
use eggmail_storage::options::HistoryMode;

use crate::settings_rig::loaded;

fn target_of(settings: &[(&str, &str)], target: &SwitchTarget) -> LoadedSettings {
    settings_of_request(&loaded(settings).layers, target).expect("the target is described")
}

fn refusal_of(settings: &[(&str, &str)], target: &SwitchTarget) -> (Option<&'static str>, String) {
    match settings_of_request(&loaded(settings).layers, target) {
        Err(SwitchError::Invalid { field, problem }) => (field, problem),
        Err(other) => panic!("{other:?}"),
        Ok(_) => panic!("{target:?} is refused"),
    }
}

fn named(name: &str) -> SwitchTarget {
    SwitchTarget::PostgresConnection { name: name.to_owned() }
}

fn egg_on(host: &str, port: Option<u16>) -> SwitchTarget {
    SwitchTarget::Postgres { host: host.to_owned(), port, database: "egg".to_owned() }
}

fn assert_connects(text: Option<&str>, user: &str, port: u16) {
    let connection = ConnectionString::parse(text.expect("a connection string")).expect("it is valid");
    let config = connection.config();
    assert_eq!(format!("{:?}", config.get_hosts()), r#"[Tcp("db.new")]"#);
    assert_eq!((config.get_ports(), config.get_dbname()), (&[port][..], Some("egg")));
    assert_eq!((connection.user(), config.get_password()), (Some(user), Some(b"hunter2".as_slice())));
}

#[test]
fn a_backend_is_named_in_any_case() {
    for (name, backend) in [
        ("postgres", Some(StorageBackend::Postgres)),
        ("PostgreSQL", Some(StorageBackend::Postgres)),
        ("SQLite", Some(StorageBackend::Sqlite)),
        ("mysql", None),
        ("", None),
    ] {
        assert_eq!(backend_of_name(name), backend, "{name}");
    }
}

#[test]
fn a_target_keeps_every_setting_it_does_not_change() {
    let key = tempfile::NamedTempFile::new().expect("a temporary file");
    std::fs::write(key.path(), [7; 32]).expect("the key is written");
    let key_file = key.path().to_str().expect("the path is text");
    let settings = loaded(&[
        ("Sqlite:DataDirectory", "/data"),
        ("History:Mode", "StatsOnly"),
        ("Retention:MetadataDays", "14"),
        ("SwitchTarget:Retention:MetadataDays", "21"),
        ("SwitchTarget:Secrets:KeyProtection", "Kms"),
        ("SwitchTarget:Secrets:KmsKeyFile", key_file),
        ("SwitchTarget:Connections:main", "Host=unused"),
    ]);
    let directory = ("Sqlite:DataDirectory".to_owned(), "/data2".to_owned());
    let target = settings_of_target(&settings.layers, StorageBackend::Sqlite, vec![directory]);
    assert!(target.is_valid(), "{:?}", target.problems);
    let storage = &target.settings.storage;
    assert_eq!(storage.sqlite.data_directory.to_str(), Some("/data2"));
    assert_eq!((storage.history.mode, storage.retention.metadata_days), (HistoryMode::StatsOnly, 21));
    assert_eq!(target.settings.secrets.key_protection, KeyProtection::Kms);
    assert_eq!(settings.settings.storage.retention.metadata_days, 14);

    let mut secrets = secret_settings_of_target(&settings.layers);
    secrets.sort();
    let expected = [("Secrets:KeyProtection", "Kms"), ("Secrets:KmsKeyFile", key_file)];
    assert_eq!(secrets, expected.map(|(key, value)| (key.to_owned(), value.to_owned())));
}

#[test]
fn a_named_connection_must_be_configured() {
    let connection = "Host=db;Database=egg;Username=mail";
    let settings = [("SwitchTarget:Connections:main", connection)];
    let target = target_of(&settings, &named("main")).settings.storage;
    assert_eq!(target.backend, StorageBackend::Postgres);
    assert_eq!(target.postgres.runtime_connection_string.as_deref(), Some(connection));

    let (field, problem) = refusal_of(&settings, &named("other"));
    assert_eq!(field, Some("target.connectionName"));
    assert!(problem.contains("'other'") && problem.contains("SwitchTarget:Connections:other"), "{problem}");
}

#[test]
fn a_host_and_a_database_replace_those_of_every_connection() {
    let settings = [
        ("SwitchTarget:Storage:Postgres:RuntimeConnectionString", "Host=x;Port=6000;Username=mail;Password=hunter2"),
        ("SwitchTarget:Storage:Postgres:OwnerConnectionString", "Host=x;Username=owner;Password=hunter2"),
    ];
    let postgres = target_of(&settings, &egg_on("db.new", None)).settings.storage.postgres;
    assert_connects(postgres.runtime_connection_string.as_deref(), "mail", 6000);
    assert_connects(postgres.owner_connection_string.as_deref(), "owner", 5432);
    assert_eq!(postgres.read_only_connection_string, None);

    let postgres = target_of(&settings, &egg_on("db.new", Some(7000))).settings.storage.postgres;
    assert_connects(postgres.runtime_connection_string.as_deref(), "mail", 7000);
}

#[test]
fn a_target_that_is_not_valid_is_refused_without_its_secrets() {
    let broken = [("SwitchTarget:Storage:Postgres:RuntimeConnectionString", "Password=hunter2;Nonsense")];
    let (field, problem) = refusal_of(&broken, &egg_on("db.new", None));
    assert_eq!(field, Some("target"));
    assert!(!problem.contains("hunter2"), "{problem}");

    let wrong_mode = [("SwitchTarget:History:Mode", "Sometimes")];
    let directory = SwitchTarget::Sqlite { directory: "/data2".to_owned() };
    let (field, problem) = refusal_of(&wrong_mode, &directory);
    assert_eq!(field, Some("target"));
    assert!(problem.starts_with("The target configuration is invalid: "), "{problem}");
}

#[test]
fn a_target_keeps_its_message_bodies_in_the_same_bucket() {
    let storage = [
        ("ObjectStorage:Endpoint", "https://objects.example"),
        ("ObjectStorage:Bucket", "mail"),
        ("ObjectStorage:Prefix", "production"),
        ("ObjectStorage:AccessKeyId", "key"),
        ("ObjectStorage:SecretAccessKey", "hunter2"),
    ];
    let directory = SwitchTarget::Sqlite { directory: "/data2".to_owned() };
    target_of(&storage, &directory);
    let same_place = [("SwitchTarget:ObjectStorage:Endpoint", "https://objects.example/")];
    target_of(&[&storage[..], &same_place].concat(), &directory);

    for elsewhere in [
        ("SwitchTarget:ObjectStorage:Endpoint", "https://other.example"),
        ("SwitchTarget:ObjectStorage:Bucket", "other"),
        ("SwitchTarget:ObjectStorage:Prefix", "staging"),
    ] {
        let (field, problem) = refusal_of(&[&storage[..], &[elsewhere]].concat(), &directory);
        assert_eq!(field, Some("target"), "{elsewhere:?}");
        assert!(problem.contains("same bucket and prefix") && !problem.contains("hunter2"), "{problem}");
    }

    let only_on_the_target = storage.map(|(key, value)| (format!("SwitchTarget:{key}"), value));
    let only_on_the_target = only_on_the_target.each_ref().map(|(key, value)| (key.as_str(), *value));
    let (_, problem) = refusal_of(&only_on_the_target, &directory);
    assert!(problem.contains("same bucket and prefix"), "{problem}");
}

#[test]
fn a_former_source_is_known_only_when_it_is_described() {
    let settings = loaded(&[("Sqlite:DataDirectory", "/data")]);
    assert!(settings_of_former_source(&settings.layers, StorageBackend::Sqlite).is_none());

    let described = loaded(&[("SwitchSource:Sqlite:DataDirectory", "/old"), ("Sqlite:DataDirectory", "/data")]);
    let former = settings_of_former_source(&described.layers, StorageBackend::Sqlite).expect("it is described");
    assert_eq!(former.settings.storage.sqlite.data_directory.to_str(), Some("/old"));
}
