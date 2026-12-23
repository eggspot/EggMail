use std::time::Duration;

use eggmail_server::settings::layers::{
    BootstrapFile, SettingInputs, SettingLayer, SettingLayers, SettingSource, key_below,
};
use eggmail_storage::StorageBackend;
use eggmail_storage::options::HistoryMode;

use crate::settings_rig::Deployment;

const HOST_NAME: (&str, &str) = ("EGGMAIL_HOSTNAME", "mail.example.com");
const ACME_EMAIL: (&str, &str) = ("EGGMAIL_ACME_EMAIL", "alias@example.com");

#[test]
fn every_layer_wins_over_the_one_below_it() {
    let relay = |host: &str| format!(r#"{{ "Delivery": {{ "Relay": {{ "Address": "{host}:587" }} }} }}"#);
    let address = |deployment: &Deployment| deployment.settings().delivery.relay.address.expect("a relay is set");
    let deployment = Deployment::new().with_stored_settings(&[("Delivery:Relay:Address", "stored.example:587")]);
    assert_eq!(address(&deployment), "stored.example:587");
    let deployment = deployment.with_settings_file(&relay("file.example"));
    assert_eq!(address(&deployment), "file.example:587");
    let deployment = deployment.with_bootstrap_file(&relay("bootstrap.example"));
    assert_eq!(address(&deployment), "bootstrap.example:587");
    let deployment = deployment.with_environment(&[("EGGMAIL_RELAY", "simple.example:587")]);
    assert_eq!(address(&deployment), "simple.example:587");
    let deployment = deployment.with_environment(&[("Delivery__Relay__Address", "long.example:587")]);
    assert_eq!(address(&deployment), "long.example:587");
    let deployment = deployment.with_arguments(&["--Delivery:Relay:Address=argument.example:587"]);
    assert_eq!(address(&deployment), "argument.example:587");
}

#[test]
fn the_simple_host_name_wins_over_the_one_a_container_runtime_sets() {
    let container = ("HOSTNAME", "3f2a1b9c0d11");
    let name = |variables: &[(&str, &str)], arguments: &[&str]| {
        Deployment::new().with_environment(variables).with_arguments(arguments).settings().host_name
    };
    assert_eq!(name(&[container], &[]), "3f2a1b9c0d11");
    assert_eq!(name(&[container, HOST_NAME], &[]), "mail.example.com");
    assert_eq!(name(&[container, HOST_NAME], &["--Hostname=other.example.com"]), "other.example.com");
}

#[test]
fn a_long_form_variable_wins_over_the_simple_one_for_every_other_key() {
    let variables =
        [HOST_NAME, ACME_EMAIL, ("Acme__Email", "long@example.com"), ("Acme__Domains__0", "long.example.com")];
    let settings = Deployment::new().with_environment(&variables).settings();
    assert_eq!(settings.acme.email.as_deref(), Some("long@example.com"));
    assert_eq!(settings.acme.domains, ["long.example.com"]);
    assert_eq!(settings.host_name, "mail.example.com");
}

#[test]
fn a_blank_value_asks_for_the_default() {
    let deployment = Deployment::new()
        .with_settings_file(r#"{ "Smtp": { "MaxRecipients": 7 } }"#)
        .with_environment(&[("Smtp__MaxRecipients", " ")]);
    assert_eq!(deployment.settings().smtp.max_recipients, 50);
}

#[test]
fn a_list_belongs_to_the_highest_layer_that_has_it() {
    let file = r#"{
        "Acme": { "Domains": ["old-one.example.com", "old-two.example.com"] },
        "Api": { "MetricsAllowedNetworks": ["10.0.0.0/8", "192.168.0.0/16"] },
        "Domains": { "Bootstrap": ["one.example", "two.example"], "MtaStsMx": ["mx1.example.com", "mx2.example.com"] }
    }"#;
    let from_file = Deployment::new().with_settings_file(file).settings();
    assert_eq!(from_file.acme.domains, ["old-one.example.com", "old-two.example.com"]);
    assert_eq!(from_file.domains.registered_at_start, ["one.example", "two.example"]);

    let variables = [HOST_NAME, ACME_EMAIL, ("EGGMAIL_DOMAINS", "new.example")];
    let from_variables = Deployment::new().with_settings_file(file).with_environment(&variables);
    let settings = from_variables.settings();
    assert_eq!(settings.acme.domains, ["mail.example.com"]);
    assert_eq!(settings.domains.registered_at_start, ["new.example"]);
    assert_eq!(settings.domains.mta_sts_mx, ["mx1.example.com", "mx2.example.com"]);
    assert_eq!(settings.api.metrics_networks.len(), 2);

    let arguments = [
        "--Api:MetricsAllowedNetworks:0=172.16.0.0/12",
        "--Domains:Bootstrap=x.example, y.example;z.example",
        "--Domains:MtaStsMx:1=second.example",
        "--Domains:MtaStsMx:0=first.example",
    ];
    let settings = from_variables.with_arguments(&arguments).settings();
    assert_eq!(settings.api.metrics_networks.len(), 1);
    assert_eq!(settings.domains.registered_at_start, ["x.example", "y.example", "z.example"]);
    assert_eq!(settings.domains.mta_sts_mx, ["first.example", "second.example"]);
}

#[test]
fn stored_settings_are_the_lowest_layer_and_lock_nothing() {
    let loaded = Deployment::new()
        .with_stored_settings(&[
            ("Retention:MetadataDays", "14"),
            ("History:Mode", "StatsOnly"),
            ("Queue:MaxLifetime", "2.00:00:00"),
            ("Written:ByAnOlderVersion", "1"),
        ])
        .with_arguments(&["--History:Mode=Full"])
        .load();
    assert!(loaded.is_valid(), "{:?}", loaded.problems);
    let storage = &loaded.settings.storage;
    assert_eq!(storage.retention.metadata_days, 14);
    assert_eq!(storage.history.mode, HistoryMode::Full);
    assert_eq!(storage.queue.max_lifetime, Duration::from_hours(48));
    assert!(loaded.is_locked("History:Mode") && !loaded.is_locked("Retention:MetadataDays"));
}

#[test]
fn arguments_are_read_in_every_documented_form() {
    for arguments in [
        &["--History:Mode=StatsOnly", "--Sqlite:QuickCheck=false"][..],
        &["--History:Mode", "StatsOnly", "--Sqlite:QuickCheck", "false"],
        &["/History:Mode=StatsOnly", "Sqlite:QuickCheck=false"],
    ] {
        let storage = Deployment::new().with_arguments(arguments).settings().storage;
        assert_eq!(
            (storage.history.mode, storage.sqlite.quick_check),
            (HistoryMode::StatsOnly, false),
            "{arguments:?}"
        );
    }

    for (arguments, part) in [
        (&["--History:Mode"][..], "--History:Mode needs a value"),
        (&["--History:Mode", "--Sqlite:QuickCheck=false"], "--History:Mode needs a value"),
        (&["StatsOnly"], "belongs to no setting"),
    ] {
        let problems = Deployment::new().with_arguments(arguments).load().problems;
        assert!(problems.iter().any(|problem| problem.contains(part)), "{arguments:?}: {problems:?}");
    }
}

#[test]
fn a_variable_of_another_program_is_ignored_and_a_misspelled_one_is_not() {
    let others = [("KUBERNETES__SERVICE__HOST", "10.0.0.1"), ("PATH", "/bin"), ("ConnectionStrings__Main", "x")];
    assert!(Deployment::new().with_environment(&others).load().is_valid());
    let problems = Deployment::new().with_environment(&[("Smtp__MaxRecipient", "5")]).load().problems;
    assert_eq!(problems, ["Smtp:MaxRecipient (from an environment variable) is not a setting of this server."]);
}

#[test]
fn a_file_that_is_not_a_settings_file_is_reported() {
    for (deployment, part) in [
        (Deployment::new().with_settings_file("{ broken"), "appsettings.json is not valid JSON (line 1"),
        (Deployment::new().with_settings_file("[1]"), "appsettings.json must hold a JSON object"),
        (Deployment::new().with_bootstrap_file("{"), "The server writes this file when the storage is switched"),
        (Deployment::new().with_settings_file(r#"{ "Smtp": { "Oops": 1 } }"#), "Smtp:Oops (from appsettings.json)"),
    ] {
        let problems = deployment.load().problems;
        assert!(problems.iter().any(|problem| problem.contains(part)), "{part}: {problems:?}");
    }
}

#[test]
fn a_settings_file_may_start_with_a_byte_order_mark_and_leave_values_out() {
    let deployment =
        Deployment::new().with_settings_file("\u{feff}{ \"Smtp\": { \"MaxRecipients\": 7, \"Chunking\": null } }");
    let smtp = deployment.settings().smtp;
    assert_eq!((smtp.max_recipients, smtp.offers_chunking), (7, true));
}

#[test]
fn the_bootstrap_file_lives_in_the_data_directory() {
    let path = |arguments: &[&str], variables: &[(&str, &str)]| {
        let inputs = SettingInputs {
            arguments: arguments.iter().map(|argument| (*argument).to_owned()).collect(),
            environment: crate::settings_rig::environment(variables),
            ..SettingInputs::default()
        };
        inputs.bootstrap_path().to_string_lossy().replace('\\', "/")
    };
    assert_eq!(path(&[], &[]), "/data/bootstrap.json");
    assert_eq!(path(&[], &[("Sqlite__DataDirectory", "/var/mail")]), "/var/mail/bootstrap.json");
    assert_eq!(
        path(&["--sqlite:datadirectory=/srv"], &[("Sqlite__DataDirectory", "/var/mail")]),
        "/srv/bootstrap.json"
    );
}

#[test]
fn a_bootstrap_file_can_be_ignored_and_replaced() {
    let deployment = Deployment::new().with_bootstrap_file(r#"{ "History": { "Mode": "StatsOnly" } }"#);
    let ignored = SettingInputs { bootstrap_file: BootstrapFile::Ignored, ..SettingInputs::default() };
    let mut layers = SettingLayers::build(&ignored);
    assert_eq!(layers.value("History:Mode"), None);
    assert_eq!(deployment.settings().storage.history.mode, HistoryMode::StatsOnly);

    layers.replace_bootstrap(vec![("Storage:Backend".to_owned(), "Postgres".to_owned())]);
    layers.replace_bootstrap(vec![("Storage:Backend".to_owned(), "Sqlite".to_owned())]);
    assert_eq!(layers.value("Storage:Backend"), Some("Sqlite"));
    assert_eq!(layers.iter().filter(|layer| layer.source() == SettingSource::BootstrapFile).count(), 1);
}

#[test]
fn the_database_variable_wins_over_the_bootstrap_file() {
    let deployment = Deployment::new()
        .with_bootstrap_file(r#"{ "Storage": { "Backend": "Sqlite" } }"#)
        .with_environment(&[("EGGMAIL_DATABASE", "Host=db;Database=eggmail;Username=eggmail")]);
    assert_eq!(deployment.settings().storage.backend, StorageBackend::Postgres);
    let overridden = deployment.with_arguments(&["--Storage:Backend=Sqlite"]);
    assert_eq!(overridden.settings().storage.backend, StorageBackend::Sqlite);
}

#[test]
fn a_section_holds_the_keys_below_it_from_every_layer() {
    let deployment = Deployment::new()
        .with_bootstrap_file(r#"{ "SwitchTarget": { "Sqlite": { "DataDirectory": "/low" } } }"#)
        .with_arguments(&["--switchtarget:History:Mode=StatsOnly", "--SwitchTarget:Sqlite:DataDirectory=/high"]);
    let layers = deployment.load().layers;
    let mut section = layers.section("SwitchTarget");
    assert_eq!(section.remove(0), ("Sqlite:DataDirectory".to_owned(), "/low".to_owned()));
    section.sort();
    let on_command_line = [("History:Mode", "StatsOnly"), ("Sqlite:DataDirectory", "/high")];
    assert_eq!(section, on_command_line.map(|(key, value)| (key.to_owned(), value.to_owned())));
    assert!(layers.section("SwitchSource").is_empty());

    let above = SettingLayer::new(SettingSource::CommandLine, [("History:Mode", "Off")]);
    assert_eq!(layers.with_layer(above).value("history:mode"), Some("Off"));
}

#[test]
fn a_key_is_below_its_whole_section_name_only() {
    for (key, section, rest) in [
        ("SwitchTarget:Sqlite:DataDirectory", "switchtarget", Some("Sqlite:DataDirectory")),
        ("SwitchTargets:Sqlite", "SwitchTarget", None),
        ("SwitchTarget", "SwitchTarget", None),
        ("Caf\u{e9}s:A", "Cafes", None),
    ] {
        assert_eq!(key_below(key, section), rest, "{key}");
    }
}
