use std::fmt;

use crate::field_scanner::skip_cfws;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MimeVersion {
    pub major: u16,
    pub minor: u16,
}

impl MimeVersion {
    pub const V1_0: Self = Self { major: 1, minor: 0 };

    pub fn is_supported(self) -> bool {
        self == Self::V1_0
    }

    pub fn parse(value: &str) -> Option<Self> {
        let (major, pos) = read_number(value, skip_cfws(value, 0))?;
        let dot = skip_cfws(value, pos);
        if value.as_bytes().get(dot) != Some(&b'.') {
            return None;
        }

        let (minor, pos) = read_number(value, skip_cfws(value, dot + 1))?;
        (skip_cfws(value, pos) == value.len()).then_some(Self { major, minor })
    }
}

impl fmt::Display for MimeVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

fn read_number(value: &str, start: usize) -> Option<(u16, usize)> {
    const MAX_DIGITS: usize = 4;
    let digits = value.as_bytes()[start..].iter().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 || digits > MAX_DIGITS {
        return None;
    }

    let end = start + digits;
    value[start..end].parse().ok().map(|number| (number, end))
}
