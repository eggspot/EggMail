use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use eggmail_server::settings::Settings;
use eggmail_server::settings::layers::SettingLayers;
use eggmail_server::settings::reader::SettingsReader;
use eggmail_server::settings::simple_variables::SIMPLE_VARIABLES;
use eggmail_server::settings::smtp::default_listeners;

const SWITCH_SECTIONS: [&str; 2] = ["SwitchTarget:", "SwitchSource:"];
const TENANT_SETTINGS: [&str; 2] = ["Sending:PerHour", "Sending:PerDay"];
const VARIABLES_OF_OTHER_TOOLS: [&str; 7] = [
    "EGGMAIL_IMAGE",
    "EGGMAIL_DB_PASSWORD",
    "EGGMAIL_SPAM_FILTER_PASSWORD",
    "EGGMAIL_BUNDLE_PASSPHRASE",
    "EGGMAIL_SERVER",
    "EGGMAIL_AGENT_KEY",
    "EGGMAIL_AGENT_KEY_FILE",
];

pub(crate) fn repository() -> PathBuf {
    let package = Path::new(env!("CARGO_MANIFEST_DIR"));
    package.ancestors().nth(2).expect("the package is two folders below the repository").to_owned()
}

fn document(path: &str) -> String {
    std::fs::read_to_string(repository().join(path)).expect("the document can be read")
}

pub(crate) fn documented_form(key: &str) -> String {
    let listeners = default_listeners();
    let of_a_listener = key.strip_prefix("Smtp:Listeners:").and_then(|rest| rest.split_once(':'));
    match of_a_listener.filter(|(name, _)| listeners.contains_key(*name)) {
        Some((_, setting)) => format!("Smtp:Listeners:<name>:{setting}"),
        None => key.to_owned(),
    }
}

pub(crate) fn keys_the_server_reads() -> BTreeSet<String> {
    let layers = SettingLayers::default();
    let reader = SettingsReader::new(&layers);
    Settings::read(&reader);
    reader.known_keys().iter().map(|key| documented_form(key)).collect()
}

fn code_spans(text: &str) -> impl Iterator<Item = &str> {
    text.lines().flat_map(|line| line.split('`').skip(1).step_by(2))
}

fn is_key(span: &str) -> bool {
    let is_part = |part: &str| {
        let is_placeholder = part.starts_with('<') && part.ends_with('>');
        is_placeholder || (!part.is_empty() && part.bytes().all(|byte| byte.is_ascii_alphanumeric()))
    };
    let starts_like_one = span.starts_with(|c: char| c.is_ascii_uppercase());
    span == "Hostname" || (starts_like_one && span.contains(':') && span.split(':').all(is_part))
}

fn variables_in(text: &str) -> impl Iterator<Item = &str> {
    let is_of_a_name = |c: char| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_';
    let names = text.split(move |c: char| !(is_of_a_name(c) || c.is_ascii_lowercase()));
    let prefixes = ["EGGMAIL_", "CLOUDFLARE_"];
    names.filter(move |name| prefixes.iter().any(|prefix| name.len() > prefix.len() && name.starts_with(prefix)))
}

#[test]
fn the_operations_guide_names_every_setting_and_no_other() {
    let guide = document("docs/operations.md");
    let documented: BTreeSet<&str> = code_spans(&guide).filter(|span| is_key(span)).collect();
    let read = keys_the_server_reads();
    let missing: Vec<_> = read.iter().filter(|key| !documented.contains(key.as_str())).collect();
    assert!(missing.is_empty(), "docs/operations.md does not document {missing:#?}");
    let is_read_elsewhere =
        |key: &str| SWITCH_SECTIONS.iter().any(|section| key.starts_with(section)) || TENANT_SETTINGS.contains(&key);
    let unknown: Vec<_> = documented.iter().filter(|key| !read.contains(**key) && !is_read_elsewhere(key)).collect();
    assert!(unknown.is_empty(), "docs/operations.md names settings nothing reads: {unknown:#?}");
}

#[test]
fn the_known_settings_include_nested_sections_listeners_and_storage() {
    let read = keys_the_server_reads();
    for key in [
        "Hostname",
        "Delivery:Throttle:MaxConnections",
        "Smtp:Listeners:<name>:Port",
        "Storage:Postgres:RuntimeConnectionString",
        "Mail:Database:Migrate",
        "Webhooks:Timeout",
        "Tls:CertificatePath",
        "Api:SessionLifetime",
    ] {
        assert!(read.contains(key), "{key}");
    }
}

#[test]
fn the_simple_variables_are_the_same_in_the_guide_and_in_the_server() {
    let guide = document("docs/operations.md");
    for variable in &SIMPLE_VARIABLES {
        assert!(guide.contains(&format!("| `{}` |", variable.name)), "no table row for {}", variable.name);
        assert!(!variable.meaning.is_empty());
    }

    let first_cells = guide.lines().filter_map(|line| line.strip_prefix("| `")?.split_once("` |"));
    for (name, _) in first_cells.filter(|(cell, _)| variables_in(cell).any(|name| name == *cell)) {
        assert!(SIMPLE_VARIABLES.iter().any(|variable| variable.name == name), "nothing reads {name}");
    }
}

#[test]
fn documents_and_deployment_files_use_only_variables_that_exist() {
    for path in [
        "README.md",
        "docs/operations.md",
        "docs/release.md",
        "deploy/README.md",
        "deploy/compose/compose.yaml",
        "deploy/compose/compose.postgres.yaml",
        "deploy/compose/compose.spam-filter.yaml",
        "deploy/kubernetes/base/kustomization.yaml",
        "deploy/kubernetes/k3s/kustomization.yaml",
        "deploy/kubernetes/k3s/eggmail.yaml",
        "deploy/compose/.env.example",
    ] {
        for name in variables_in(&document(path)) {
            let is_known = SIMPLE_VARIABLES.iter().any(|variable| variable.name == name);
            assert!(
                is_known || VARIABLES_OF_OTHER_TOOLS.contains(&name),
                "{path} mentions {name}, which nothing reads"
            );
        }
    }
}

#[test]
fn a_simple_variable_stands_for_settings_that_exist() {
    let read = keys_the_server_reads();
    for (variable, key) in
        SIMPLE_VARIABLES.iter().flat_map(|variable| variable.keys.iter().map(move |key| (variable, key)))
    {
        assert!(read.contains(*key), "{} stands for {key}, which nothing reads", variable.name);
    }
}
