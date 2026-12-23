use std::cell::RefCell;
use std::collections::BTreeSet;

use super::layers::{HOST_NAME_KEY, SettingLayers, SettingSource};
use super::problems::Problems;
use super::values::SettingValue;

const SWITCH_SECTIONS: [&str; 2] = ["SwitchTarget", "SwitchSource"];
const CONNECTIONS: &str = "Connections:";

pub struct SettingsReader<'l> {
    layers: &'l SettingLayers,
    prefix: String,
    known: RefCell<BTreeSet<String>>,
    problems: RefCell<Problems>,
}

impl<'l> SettingsReader<'l> {
    pub fn new(layers: &'l SettingLayers) -> Self {
        Self::below(layers, "")
    }

    pub fn below(layers: &'l SettingLayers, prefix: &str) -> Self {
        Self { layers, prefix: prefix.to_owned(), known: RefCell::default(), problems: RefCell::default() }
    }

    pub fn value<T: SettingValue>(&self, key: &str, default: T) -> T {
        self.optional(key).unwrap_or(default)
    }

    pub fn optional<T: SettingValue>(&self, key: &str) -> Option<T> {
        self.note(key);
        let text = self.layers.value(&self.full(key))?;
        self.parsed(key, text)
    }

    pub fn values<T: SettingValue>(&self, key: &str) -> Vec<T> {
        self.note(key);
        let entries = self.layers.list(&self.full(key));
        entries.into_iter().filter_map(|text| self.parsed(key, text)).collect()
    }

    pub fn names_under(&self, key: &str) -> Vec<String> {
        self.layers.names_under(&self.full(key))
    }

    pub fn note(&self, key: &str) {
        self.known.borrow_mut().insert(key.to_owned());
    }

    pub fn known_keys(&self) -> BTreeSet<String> {
        self.known.borrow().clone()
    }

    pub fn finish(self) -> Problems {
        let mut problems = self.problems.into_inner();
        let known = KnownKeys::of(&self.known.into_inner());
        for layer in self.layers.iter().filter(|layer| layer.source() != SettingSource::StoredSettings) {
            for key in layer.keys().filter(|key| !known.has(key, layer.source())) {
                problems.add(format!("{key} (from {}) is not a setting of this server.", layer.source().describe()));
            }
        }

        problems
    }

    fn full(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    fn parsed<T: SettingValue>(&self, key: &str, text: &str) -> Option<T> {
        let value = T::parse(text);
        if value.is_none() {
            self.problems.borrow_mut().add(format!("{} must be {}.", self.full(key), T::expected()));
        }

        value
    }
}

struct KnownKeys {
    keys: BTreeSet<String>,
    sections: BTreeSet<String>,
}

impl KnownKeys {
    fn of(keys: &BTreeSet<String>) -> Self {
        let keys: BTreeSet<_> = keys.iter().map(|key| key.to_ascii_lowercase()).collect();
        let sections = keys.iter().filter_map(|key| Some(key.split_once(':')?.0.to_owned())).collect();
        Self { keys, sections }
    }

    fn has(&self, key: &str, source: SettingSource) -> bool {
        let Some((section, rest)) = key.split_once(':') else {
            return key.eq_ignore_ascii_case(HOST_NAME_KEY);
        };
        if SWITCH_SECTIONS.iter().any(|name| section.eq_ignore_ascii_case(name)) {
            let is_connection =
                rest.get(..CONNECTIONS.len()).is_some_and(|start| start.eq_ignore_ascii_case(CONNECTIONS));
            return is_connection || self.has_exactly(rest);
        }

        let is_of_another_program =
            source == SettingSource::Environment && !self.sections.contains(&section.to_ascii_lowercase());
        is_of_another_program || self.has_exactly(key)
    }

    fn has_exactly(&self, key: &str) -> bool {
        let key = key.to_ascii_lowercase();
        let without_index = key.rsplit_once(':').filter(|(_, last)| last.bytes().all(|byte| byte.is_ascii_digit()));
        self.keys.contains(&key) || without_index.is_some_and(|(list, _)| self.keys.contains(list))
    }
}
