use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

use serde_json::Value;

use super::simple_variables::{self, SimpleVariables};

pub const SETTINGS_FILE_NAME: &str = "appsettings.json";
pub const BOOTSTRAP_FILE_NAME: &str = "bootstrap.json";
pub const DATA_DIRECTORY_KEY: &str = "Sqlite:DataDirectory";
pub const HOST_NAME_KEY: &str = "Hostname";
const DEFAULT_DATA_DIRECTORY: &str = "/data";

pub type Environment = BTreeMap<String, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingSource {
    StoredSettings,
    SettingsFile,
    BootstrapFile,
    SimpleVariables,
    Environment,
    CommandLine,
}

impl SettingSource {
    pub fn describe(self) -> &'static str {
        match self {
            Self::StoredSettings => "the stored settings",
            Self::SettingsFile => SETTINGS_FILE_NAME,
            Self::BootstrapFile => "the bootstrap file",
            Self::SimpleVariables => "an EGGMAIL_ environment variable",
            Self::Environment => "an environment variable",
            Self::CommandLine => "the command line",
        }
    }
}

#[derive(Clone)]
pub struct SettingLayer {
    source: SettingSource,
    entries: BTreeMap<String, Entry>,
}

#[derive(Clone)]
struct Entry {
    key: String,
    value: String,
}

impl SettingLayer {
    pub fn new<K: Into<String>, V: Into<String>>(
        source: SettingSource,
        values: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        let entries = values.into_iter().map(|(key, value)| {
            let key = key.into();
            (key.to_ascii_lowercase(), Entry { key, value: value.into() })
        });
        Self { source, entries: entries.collect() }
    }

    pub fn source(&self) -> SettingSource {
        self.source
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.entries.values().map(|entry| entry.key.as_str())
    }

    pub fn value(&self, key: &str) -> Option<&str> {
        self.entries.get(&key.to_ascii_lowercase()).map(|entry| entry.value.as_str())
    }

    pub fn spelling_of(&self, key: &str) -> Option<&str> {
        self.entries.get(&key.to_ascii_lowercase()).map(|entry| entry.key.as_str())
    }

    fn indexed_values(&self, key: &str) -> Vec<&str> {
        let prefix = format!("{}:", key.to_ascii_lowercase());
        let below = self.entries.range(prefix.clone()..).take_while(|(key, _)| key.starts_with(&prefix));
        let mut indexed: Vec<_> = below
            .filter_map(|(key, entry)| Some((key[prefix.len()..].parse::<usize>().ok()?, entry.value.as_str())))
            .collect();
        indexed.sort_by_key(|(index, _)| *index);
        indexed.into_iter().map(|(_, value)| value).collect()
    }
}

#[derive(Clone, Default)]
pub struct SettingLayers {
    layers: Vec<SettingLayer>,
    problems: Vec<String>,
    bootstrap_file: PathBuf,
}

#[derive(Clone, Default)]
pub enum BootstrapFile {
    #[default]
    InDataDirectory,
    At(PathBuf),
    Ignored,
}

#[derive(Clone, Default)]
pub struct SettingInputs {
    pub arguments: Vec<String>,
    pub environment: Environment,
    pub settings_file: Option<PathBuf>,
    pub bootstrap_file: BootstrapFile,
    pub stored_settings: Vec<(String, String)>,
}

impl SettingInputs {
    pub fn of_this_process(arguments: Vec<String>) -> Self {
        let variables = std::env::vars_os();
        let environment =
            variables.filter_map(|(name, value)| Some((name.into_string().ok()?, value.into_string().ok()?)));
        let program = std::env::current_exe().ok();
        let settings_file = program.and_then(|program| Some(program.parent()?.join(SETTINGS_FILE_NAME)));
        Self { arguments, environment: environment.collect(), settings_file, ..Self::default() }
    }

    pub fn bootstrap_path(&self) -> PathBuf {
        let arguments = parse_arguments(&self.arguments).0;
        let on_command_line = arguments.iter().rev().find(|(key, _)| key.eq_ignore_ascii_case(DATA_DIRECTORY_KEY));
        let in_environment = || self.environment.get("Sqlite__DataDirectory");
        let directory = on_command_line.map(|(_, value)| value).or_else(in_environment).filter(|text| !is_blank(text));
        Path::new(directory.map_or(DEFAULT_DATA_DIRECTORY, String::as_str)).join(BOOTSTRAP_FILE_NAME)
    }
}

impl SettingLayers {
    pub fn of(layers: Vec<SettingLayer>) -> Self {
        Self { layers, ..Self::default() }
    }

    pub fn build(inputs: &SettingInputs) -> Self {
        let bootstrap_file = inputs.bootstrap_path();
        let mut built = Self { bootstrap_file: bootstrap_file.clone(), ..Self::default() };
        built.push(SettingSource::StoredSettings, inputs.stored_settings.clone());
        if let Some(path) = &inputs.settings_file {
            built.push_file(SettingSource::SettingsFile, path);
        }

        match &inputs.bootstrap_file {
            BootstrapFile::InDataDirectory => built.push_file(SettingSource::BootstrapFile, &bootstrap_file),
            BootstrapFile::At(path) => built.push_file(SettingSource::BootstrapFile, path),
            BootstrapFile::Ignored => {}
        }

        let SimpleVariables { values, problems } = simple_variables::translate(&inputs.environment);
        built.problems.extend(problems);
        let (host_name, others): (Vec<_>, Vec<_>) = values.into_iter().partition(|(key, _)| key == HOST_NAME_KEY);
        built.push(SettingSource::SimpleVariables, others);
        built.push(SettingSource::Environment, long_form_variables(&inputs.environment));
        built.push(SettingSource::SimpleVariables, host_name);
        let (arguments, problems) = parse_arguments(&inputs.arguments);
        built.problems.extend(problems);
        built.push(SettingSource::CommandLine, arguments);
        built
    }

    pub fn bootstrap_file(&self) -> &Path {
        &self.bootstrap_file
    }

    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &SettingLayer> {
        self.layers.iter()
    }

    pub fn value(&self, key: &str) -> Option<&str> {
        self.source_of(key)?.value(key)
    }

    pub fn source_of(&self, key: &str) -> Option<&SettingLayer> {
        let highest = self.layers.iter().rev().find(|layer| layer.value(key).is_some());
        highest.filter(|layer| layer.value(key).is_some_and(|value| !is_blank(value)))
    }

    pub fn list(&self, key: &str) -> Vec<&str> {
        for layer in self.layers.iter().rev() {
            let indexed = layer.indexed_values(key);
            let whole = layer.value(key);
            if whole.is_some() || !indexed.is_empty() {
                return whole.into_iter().chain(indexed).flat_map(split_list).collect();
            }
        }

        Vec::new()
    }

    pub fn names_under(&self, key: &str) -> Vec<String> {
        let prefix = format!("{}:", key.to_ascii_lowercase());
        let mut names: BTreeMap<String, String> = BTreeMap::new();
        for entry in self.layers.iter().flat_map(|layer| layer.entries.values()) {
            let is_below = entry.key.to_ascii_lowercase().starts_with(&prefix);
            if let Some(name) = is_below.then(|| entry.key[prefix.len()..].split(':').next().unwrap_or_default()) {
                names.entry(name.to_ascii_lowercase()).or_insert_with(|| name.to_owned());
            }
        }

        names.into_values().collect()
    }

    pub fn section(&self, name: &str) -> Vec<(String, String)> {
        let entries = self.layers.iter().flat_map(|layer| layer.entries.values());
        let below = entries.filter_map(|entry| Some((key_below(&entry.key, name)?.to_owned(), entry.value.clone())));
        below.collect()
    }

    pub fn with_layer(mut self, layer: SettingLayer) -> Self {
        self.layers.push(layer);
        self
    }

    pub fn has_value(&self, key: &str) -> bool {
        self.layers.iter().any(|layer| layer.value(key).is_some())
    }

    pub fn is_empty(&self) -> bool {
        self.layers.iter().all(|layer| layer.entries.is_empty())
    }

    pub fn replace_bootstrap(&mut self, values: Vec<(String, String)>) {
        let bootstrap = SettingLayer::new(SettingSource::BootstrapFile, values);
        match self.layers.iter_mut().find(|layer| layer.source == SettingSource::BootstrapFile) {
            Some(layer) => *layer = bootstrap,
            None => {
                let is_lower = |layer: &SettingLayer| {
                    matches!(layer.source, SettingSource::StoredSettings | SettingSource::SettingsFile)
                };
                let position = self.layers.iter().take_while(|layer| is_lower(layer)).count();
                self.layers.insert(position, bootstrap);
            }
        }
    }

    fn push(&mut self, source: SettingSource, values: Vec<(String, String)>) {
        self.layers.push(SettingLayer::new(source, values));
    }

    fn push_file(&mut self, source: SettingSource, path: &Path) {
        match read_settings_file(path) {
            Ok(values) => self.push(source, values),
            Err(problem) => self.problems.push(problem),
        }
    }
}

pub fn read_settings_file(path: &Path) -> Result<Vec<(String, String)>, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("{} cannot be read: {error}", path.display())),
    };
    let content = serde_json::from_str(text.trim_start_matches('\u{feff}'));
    let is_bootstrap = path.file_name() == Some(OsStr::new(BOOTSTRAP_FILE_NAME));
    match content {
        Ok(content @ Value::Object(_)) => {
            let mut values = Vec::new();
            flatten("", &content, &mut values);
            Ok(values)
        }
        Ok(_) => Err(format!("{} must hold a JSON object.", path.display())),
        Err(error) => {
            let advice = if is_bootstrap { " The server writes this file when the storage is switched." } else { "" };
            let (line, column) = (error.line(), error.column());
            Err(format!("{} is not valid JSON (line {line}, column {column}).{advice}", path.display()))
        }
    }
}

fn flatten(key: &str, value: &Value, values: &mut Vec<(String, String)>) {
    let below = |name: &str| if key.is_empty() { name.to_owned() } else { format!("{key}:{name}") };
    match value {
        Value::Null => {}
        Value::Bool(value) => values.push((key.to_owned(), value.to_string())),
        Value::Number(number) => values.push((key.to_owned(), number.to_string())),
        Value::String(text) => values.push((key.to_owned(), text.clone())),
        Value::Array(items) => {
            for (index, item) in items.iter().enumerate() {
                flatten(&below(&index.to_string()), item, values);
            }
        }
        Value::Object(members) => {
            for (name, member) in members {
                flatten(&below(name), member, values);
            }
        }
    }
}

fn long_form_variables(environment: &Environment) -> Vec<(String, String)> {
    let variables = environment.iter().map(|(name, value)| (name.replace("__", ":"), value.clone()));
    variables.filter(|(key, _)| key.contains(':') || key.eq_ignore_ascii_case(HOST_NAME_KEY)).collect()
}

fn parse_arguments(arguments: &[String]) -> (Vec<(String, String)>, Vec<String>) {
    let mut values = Vec::new();
    let mut problems = Vec::new();
    let mut remaining = arguments.iter().peekable();
    while let Some(argument) = remaining.next() {
        let named = argument.strip_prefix("--").or_else(|| argument.strip_prefix('/'));
        match (argument.split_once('='), named) {
            (Some(_), Some(named)) => {
                let (key, value) = named.split_once('=').unwrap_or((named, ""));
                values.push((key.to_owned(), value.to_owned()));
            }
            (None, Some(key)) => match remaining.next_if(|next| !next.starts_with("--")) {
                Some(value) => values.push((key.to_owned(), value.clone())),
                None => problems.push(format!("--{key} needs a value: --{key}=...")),
            },
            (Some((key, value)), None) => values.push((key.to_owned(), value.to_owned())),
            (None, None) => problems.push("The command line has a value that belongs to no setting.".to_owned()),
        }
    }

    (values, problems)
}

pub fn key_below<'k>(key: &'k str, section: &str) -> Option<&'k str> {
    let is_below = key.get(..section.len()).is_some_and(|start| start.eq_ignore_ascii_case(section));
    is_below.then(|| key[section.len()..].strip_prefix(':')).flatten()
}

fn split_list(text: &str) -> impl Iterator<Item = &str> {
    text.split([',', ';', ' ', '\t', '\n', '\r']).filter(|entry| !entry.is_empty())
}

fn is_blank(text: &str) -> bool {
    text.trim().is_empty()
}
