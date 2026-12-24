use std::ops::{BitOr, BitOrAssign};

use crate::tokens::is_atom_byte;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash)]
pub struct SystemFlags(u8);

impl SystemFlags {
    pub const NONE: Self = Self(0);
    pub const ANSWERED: Self = Self(1);
    pub const FLAGGED: Self = Self(2);
    pub const DELETED: Self = Self(4);
    pub const SEEN: Self = Self(8);
    pub const DRAFT: Self = Self(16);
    pub const ALL: Self = Self(31);

    pub fn contains(self, flags: Self) -> bool {
        self.0 & flags.0 == flags.0
    }

    #[must_use]
    pub fn without(self, flags: Self) -> Self {
        Self(self.0 & !flags.0)
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    fn named(name: &str) -> Option<Self> {
        NAMES.iter().find(|(known, _)| known.eq_ignore_ascii_case(name)).map(|(_, flag)| *flag)
    }
}

const NAMES: [(&str, SystemFlags); 5] = [
    ("\\Answered", SystemFlags::ANSWERED),
    ("\\Flagged", SystemFlags::FLAGGED),
    ("\\Deleted", SystemFlags::DELETED),
    ("\\Seen", SystemFlags::SEEN),
    ("\\Draft", SystemFlags::DRAFT),
];

impl BitOr for SystemFlags {
    type Output = Self;

    fn bitor(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

impl BitOrAssign for SystemFlags {
    fn bitor_assign(&mut self, other: Self) {
        self.0 |= other.0;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FlagSet {
    pub system: SystemFlags,
    pub keywords: Vec<String>,
}

impl FlagSet {
    pub fn has_keyword(&self, keyword: &str) -> bool {
        self.keywords.iter().any(|known| known.eq_ignore_ascii_case(keyword))
    }

    pub(crate) fn add_named(&mut self, name: String) {
        if name.starts_with('\\') {
            self.system |= SystemFlags::named(&name).unwrap_or_default();
        } else {
            self.add_keyword(name);
        }
    }

    pub(crate) fn add_keyword(&mut self, keyword: String) {
        if !self.has_keyword(&keyword) {
            self.keywords.push(keyword);
        }
    }

    pub(crate) fn append_to(&self, output: &mut Vec<u8>) {
        output.push(b'(');
        self.append_names(output);
        output.push(b')');
    }

    pub(crate) fn append_names(&self, output: &mut Vec<u8>) {
        let system = NAMES.iter().filter(|(_, flag)| self.system.contains(*flag)).map(|(name, _)| *name);
        let keywords = self.keywords.iter().map(String::as_str).filter(|keyword| is_atom(keyword));
        for (position, name) in system.chain(keywords).enumerate() {
            if position > 0 {
                output.push(b' ');
            }

            output.extend_from_slice(name.as_bytes());
        }
    }
}

fn is_atom(text: &str) -> bool {
    !text.is_empty() && text.is_ascii() && text.bytes().all(is_atom_byte)
}
