use std::collections::HashMap;
use std::sync::{Arc, PoisonError, RwLock};

use eggmail_storage::records::{TlsPolicy, TlsPolicyLevel};
use eggmail_tls::{TlsLevel, TlsPreferences};

#[derive(Default)]
struct Patterns {
    exact: HashMap<String, TlsLevel>,
    suffixes: Vec<(String, TlsLevel)>,
    any: Option<TlsLevel>,
}

pub struct TlsPolicyTable {
    preferences: TlsPreferences,
    patterns: RwLock<Arc<Patterns>>,
}

impl TlsPolicyTable {
    pub fn new(preferences: TlsPreferences) -> Self {
        Self { preferences, patterns: RwLock::default() }
    }

    pub fn update(&self, policies: &[TlsPolicy]) {
        let mut patterns = Patterns::default();
        for policy in policies {
            let pattern = normalized(&policy.domain_pattern);
            let level = level_of(policy.level);
            if pattern == "*" {
                patterns.any = Some(level);
            } else if pattern.starts_with("*.") {
                patterns.suffixes.push((pattern[1..].to_owned(), level));
            } else if !pattern.is_empty() {
                patterns.exact.insert(pattern, level);
            }
        }

        patterns.suffixes.sort_by_key(|(suffix, _)| std::cmp::Reverse(suffix.len()));
        *self.patterns.write().unwrap_or_else(PoisonError::into_inner) = Arc::new(patterns);
    }

    pub fn preferences_for(&self, recipient_domain: &str) -> TlsPreferences {
        let patterns = Arc::clone(&self.patterns.read().unwrap_or_else(PoisonError::into_inner));
        let domain = normalized(recipient_domain);
        let suffix_level = || {
            let matching = patterns.suffixes.iter().find(|(suffix, _)| domain.ends_with(suffix.as_str()));
            matching.map(|(_, level)| *level)
        };
        let level = patterns.exact.get(&domain).copied().or_else(suffix_level).or(patterns.any);
        TlsPreferences { level: level.unwrap_or(self.preferences.level), ..self.preferences }
    }
}

fn normalized(name: &str) -> String {
    name.trim().trim_end_matches('.').to_ascii_lowercase()
}

fn level_of(level: TlsPolicyLevel) -> TlsLevel {
    match level {
        TlsPolicyLevel::None => TlsLevel::None,
        TlsPolicyLevel::May => TlsLevel::May,
        TlsPolicyLevel::Encrypt => TlsLevel::Encrypt,
        TlsPolicyLevel::Verify => TlsLevel::Verify,
    }
}
