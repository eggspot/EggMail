use std::borrow::Cow;
use std::collections::HashSet;
use std::sync::LazyLock;

use idna::AsciiDenyList;
use idna::uts46::{DnsLength, Hyphens, Uts46};

pub const BUNDLED_LIST: &str = include_str!("../data/public_suffix_list.dat");
const MAX_LENGTH: usize = 253;
const MAX_LABEL_LENGTH: usize = 63;

static BUNDLED: LazyLock<PublicSuffixList> =
    LazyLock::new(|| PublicSuffixList::parse(BUNDLED_LIST, PrivateDomains::Included));

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrivateDomains {
    Included,
    Excluded,
}

#[derive(Debug, Clone, Default)]
pub struct PublicSuffixList {
    version: Option<String>,
    rule_count: usize,
    rules: HashSet<Box<str>>,
    wildcard_parents: HashSet<Box<str>>,
    exceptions: HashSet<Box<str>>,
}

impl PublicSuffixList {
    pub fn bundled() -> &'static Self {
        &BUNDLED
    }

    pub fn parse(text: &str, private_domains: PrivateDomains) -> Self {
        let mut list = Self::default();
        let mut is_in_private_section = false;
        for line in text.lines().map(str::trim) {
            if let Some(comment) = line.strip_prefix("//") {
                if comment.contains("===BEGIN PRIVATE DOMAINS===") {
                    is_in_private_section = true;
                } else if comment.contains("===END PRIVATE DOMAINS===") {
                    is_in_private_section = false;
                } else if let (None, Some(version)) = (&list.version, comment.trim_start().strip_prefix("VERSION:")) {
                    list.version = Some(version.trim().to_owned());
                }
            } else if private_domains == PrivateDomains::Included || !is_in_private_section {
                list.add_rule(line.split([' ', '\t']).next().unwrap_or(line));
            }
        }

        list
    }

    fn add_rule(&mut self, rule: &str) {
        let (rule, is_exception) = match rule.strip_prefix('!') {
            Some(exception) => (exception, true),
            None => (rule, false),
        };
        let Some(rule) = to_ascii(rule).filter(|rule| !rule.is_empty()) else {
            return;
        };
        self.rule_count += 1;
        if is_exception {
            self.exceptions.insert(rule.into());
        } else if let Some(parent) = rule.strip_prefix("*.") {
            self.wildcard_parents.insert(parent.into());
        } else {
            self.rules.insert(rule.into());
        }
    }

    pub fn version(&self) -> Option<&str> {
        self.version.as_deref()
    }

    pub fn rule_count(&self) -> usize {
        self.rule_count
    }

    pub fn public_suffix(&self, domain: &str) -> Option<String> {
        let name = normalize(domain)?;
        let endings = endings(&name);
        Some(endings[self.suffix_index(&endings)].to_owned())
    }

    pub fn organizational_domain(&self, domain: &str) -> String {
        let Some(name) = normalize(domain) else {
            let unusable = domain.trim();
            return unusable.strip_suffix('.').unwrap_or(unusable).to_lowercase();
        };
        let endings = endings(&name);
        endings[self.suffix_index(&endings).saturating_sub(1)].to_owned()
    }

    pub fn is_public_suffix(&self, domain: &str) -> bool {
        normalize(domain).is_some_and(|name| self.suffix_index(&endings(&name)) == 0)
    }

    pub fn have_same_organizational_domain(&self, first: &str, second: &str) -> bool {
        self.organizational_domain(first) == self.organizational_domain(second)
    }

    fn suffix_index(&self, endings: &[&str]) -> usize {
        let last = endings.len() - 1;
        if let Some(exception) = endings.iter().position(|ending| self.exceptions.contains(*ending)) {
            return (exception + 1).min(last);
        }

        let is_suffix = |index: usize| {
            let parent = endings.get(index + 1);
            self.rules.contains(endings[index]) || parent.is_some_and(|parent| self.wildcard_parents.contains(*parent))
        };
        (0..endings.len()).find(|index| is_suffix(*index)).unwrap_or(last)
    }
}

fn endings(name: &str) -> Vec<&str> {
    let after_dots = name.match_indices('.').map(|(dot, _)| &name[dot + 1..]);
    std::iter::once(name).chain(after_dots).collect()
}

fn normalize(domain: &str) -> Option<String> {
    let name = domain.trim();
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.len() > MAX_LENGTH {
        return None;
    }

    let name = to_ascii(name)?;
    let has_valid_labels = name.split('.').all(|label| !label.is_empty() && label.len() <= MAX_LABEL_LENGTH);
    (has_valid_labels && name.len() <= MAX_LENGTH).then_some(name)
}

fn to_ascii(name: &str) -> Option<String> {
    let ascii = if name.is_ascii() {
        Cow::Borrowed(name)
    } else {
        Uts46::new().to_ascii(name.as_bytes(), AsciiDenyList::EMPTY, Hyphens::Allow, DnsLength::Ignore).ok()?
    };
    Some(ascii.to_ascii_lowercase())
}
