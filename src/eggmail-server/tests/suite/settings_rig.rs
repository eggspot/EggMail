use std::path::Path;

use eggmail_server::settings::layers::{
    BOOTSTRAP_FILE_NAME, BootstrapFile, Environment, SETTINGS_FILE_NAME, SettingInputs, SettingLayer, SettingLayers,
    SettingSource,
};
use eggmail_server::settings::{LoadedSettings, Settings};
use tempfile::TempDir;

pub(crate) fn loaded(values: &[(&str, &str)]) -> LoadedSettings {
    let values = values.iter().copied();
    LoadedSettings::of_layers(SettingLayers::of(vec![SettingLayer::new(SettingSource::CommandLine, values)]))
}

pub(crate) fn valid(values: &[(&str, &str)]) -> Settings {
    let loaded = loaded(values);
    assert!(loaded.is_valid(), "{values:?}: {:?}", loaded.problems);
    *loaded.settings
}

pub(crate) fn problems(values: &[(&str, &str)]) -> Vec<String> {
    loaded(values).problems
}

pub(crate) fn names_a_problem(values: &[(&str, &str)], part: &str) {
    let problems = problems(values);
    assert!(problems.iter().any(|problem| problem.contains(part)), "{values:?}: {part} is not in {problems:?}");
}

pub(crate) struct Deployment {
    directory: TempDir,
    inputs: SettingInputs,
}

impl Deployment {
    pub(crate) fn new() -> Self {
        let directory = tempfile::tempdir().expect("a temporary directory can be made");
        let inputs = SettingInputs {
            settings_file: Some(directory.path().join(SETTINGS_FILE_NAME)),
            bootstrap_file: BootstrapFile::At(directory.path().join(BOOTSTRAP_FILE_NAME)),
            ..SettingInputs::default()
        };
        Self { directory, inputs }
    }

    pub(crate) fn directory(&self) -> &Path {
        self.directory.path()
    }

    pub(crate) fn with_settings_file(self, json: &str) -> Self {
        self.write(SETTINGS_FILE_NAME, json);
        self
    }

    pub(crate) fn with_bootstrap_file(self, json: &str) -> Self {
        self.write(BOOTSTRAP_FILE_NAME, json);
        self
    }

    pub(crate) fn with_environment(mut self, variables: &[(&str, &str)]) -> Self {
        self.inputs.environment.extend(environment(variables));
        self
    }

    pub(crate) fn with_arguments(mut self, arguments: &[&str]) -> Self {
        self.inputs.arguments = arguments.iter().map(|argument| (*argument).to_owned()).collect();
        self
    }

    pub(crate) fn with_stored_settings(mut self, settings: &[(&str, &str)]) -> Self {
        let owned = settings.iter().map(|(key, value)| ((*key).to_owned(), (*value).to_owned()));
        self.inputs.stored_settings = owned.collect();
        self
    }

    pub(crate) fn load(&self) -> LoadedSettings {
        LoadedSettings::load(&self.inputs)
    }

    pub(crate) fn settings(&self) -> Settings {
        let loaded = self.load();
        assert!(loaded.is_valid(), "{:?}", loaded.problems);
        *loaded.settings
    }

    fn write(&self, name: &str, content: &str) {
        std::fs::write(self.directory().join(name), content).expect("a file can be written");
    }
}

pub(crate) fn environment(variables: &[(&str, &str)]) -> Environment {
    variables.iter().map(|(name, value)| ((*name).to_owned(), (*value).to_owned())).collect()
}
