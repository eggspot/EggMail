use std::path::{Path, PathBuf};

use crate::settings_documentation::{documented_form, keys_the_server_reads, repository};

const PLACES_WITH_SETTINGS: [&str; 3] = ["deploy", "bench/compare", "bench/soak"];

fn files_below(directory: &Path) -> Vec<PathBuf> {
    let entries = std::fs::read_dir(directory).expect("the directory can be listed");
    let paths = entries.map(|entry| entry.expect("the entry can be read").path());
    paths.flat_map(|path| if path.is_dir() { files_below(&path) } else { vec![path] }).collect()
}

fn setting_variables(text: &str) -> impl Iterator<Item = &str> {
    let words = text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'));
    let is_a_setting = |word: &&str| {
        word.contains("__") && !word.ends_with('_') && word.starts_with(|c: char| c.is_ascii_uppercase())
    };
    words.filter(is_a_setting)
}

fn key_of(variable: &str) -> String {
    let key = variable.replace("__", ":");
    let list = key.rsplit_once(':').filter(|(_, last)| last.bytes().all(|byte| byte.is_ascii_digit()));
    documented_form(list.map_or(key.as_str(), |(list, _)| list))
}

#[test]
fn deployment_files_set_only_settings_the_server_knows() {
    let read = keys_the_server_reads();
    let mut looked_at = 0;
    for file in PLACES_WITH_SETTINGS.iter().flat_map(|place| files_below(&repository().join(place))) {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        for variable in setting_variables(&text) {
            looked_at += 1;
            assert!(read.contains(&key_of(variable)), "{} sets {variable}, which nothing reads", file.display());
        }
    }

    assert!(looked_at > 40, "only {looked_at} settings were found in the deployment files");
}

#[test]
fn the_image_sets_nothing_that_would_outrank_a_simple_variable() {
    let dockerfile = std::fs::read_to_string(repository().join("Dockerfile")).expect("the Dockerfile can be read");
    let (_, last_stage) = dockerfile.rsplit_once("\nFROM ").expect("the Dockerfile has more than one stage");
    let environment: Vec<_> = last_stage.lines().filter(|line| line.starts_with("ENV ")).collect();
    assert!(environment.is_empty(), "{environment:?}");
}

#[test]
fn every_port_of_the_image_is_one_the_server_listens_on() {
    let dockerfile = std::fs::read_to_string(repository().join("Dockerfile")).expect("the Dockerfile can be read");
    let exposed = dockerfile.lines().find_map(|line| line.strip_prefix("EXPOSE ")).expect("the image names its ports");
    let guide = std::fs::read_to_string(repository().join("docs/operations.md")).expect("the guide can be read");
    for port in exposed.split(' ') {
        assert!(guide.contains(&format!("\n| {port} | ")), "docs/operations.md has no row for port {port}");
    }
}
