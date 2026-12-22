use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::net::{Ipv4Addr, Ipv6Addr};
use std::str::FromStr;

use idna::AsciiDenyList;
use idna::uts46::{DnsLength, Hyphens, Uts46};

pub const MAX_LOCAL_PART_LENGTH: usize = 64;
pub const MAX_DOMAIN_LENGTH: usize = 255;
pub const MAX_PATH_LENGTH: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Hash, Default)]
pub struct EmailAddress {
    text: Box<str>,
    separator: usize,
    international: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidEmailAddress;

impl fmt::Display for InvalidEmailAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("not a valid mailbox")
    }
}

impl Error for InvalidEmailAddress {}

struct Parts<'a> {
    local: &'a str,
    domain: Cow<'a, str>,
    international: bool,
}

impl EmailAddress {
    pub fn null() -> Self {
        Self::default()
    }

    pub fn parse(mailbox: &str, allow_utf8: bool) -> Result<Self, InvalidEmailAddress> {
        let parts = split(mailbox, allow_utf8).ok_or(InvalidEmailAddress)?;
        let mut text = String::with_capacity(parts.local.len() + 1 + parts.domain.len());
        text.push_str(parts.local);
        text.push('@');
        text.push_str(&parts.domain);
        Ok(Self { text: text.into(), separator: parts.local.len(), international: parts.international })
    }

    pub fn parse_domain(mailbox: &str, allow_utf8: bool) -> Result<Cow<'_, str>, InvalidEmailAddress> {
        split(mailbox, allow_utf8).map(|parts| parts.domain).ok_or(InvalidEmailAddress)
    }

    pub fn local_part(&self) -> &str {
        &self.text[..self.separator]
    }

    pub fn domain(&self) -> &str {
        self.text.get(self.separator + 1..).unwrap_or_default()
    }

    pub fn as_str(&self) -> &str {
        &self.text
    }

    pub fn is_null(&self) -> bool {
        self.text.is_empty()
    }

    pub fn is_international(&self) -> bool {
        self.international
    }

    pub fn requires_smtp_utf8(&self) -> bool {
        !self.local_part().is_ascii()
    }

    pub fn is_address_literal(&self) -> bool {
        self.domain().starts_with('[')
    }

    pub fn to_path(&self) -> String {
        format!("<{}>", self.text)
    }
}

impl fmt::Display for EmailAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.text)
    }
}

impl FromStr for EmailAddress {
    type Err = InvalidEmailAddress;

    fn from_str(mailbox: &str) -> Result<Self, Self::Err> {
        Self::parse(mailbox, true)
    }
}

fn split(mailbox: &str, allow_utf8: bool) -> Option<Parts<'_>> {
    if mailbox.is_empty() || mailbox.chars().count() > MAX_PATH_LENGTH {
        return None;
    }

    let separator = find_domain_separator(mailbox)?;
    let local = &mailbox[..separator];
    let domain = &mailbox[separator + 1..];
    if !is_valid_local_part(local, allow_utf8) {
        return None;
    }

    let normalized = normalize_domain(domain, allow_utf8)?;
    Some(Parts { local, domain: normalized, international: !local.is_ascii() || !domain.is_ascii() })
}

fn find_domain_separator(mailbox: &str) -> Option<usize> {
    let mut quoted = false;
    let mut escaped = false;
    let mut last = None;
    for (index, byte) in mailbox.bytes().enumerate() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' if quoted => escaped = true,
            b'"' => quoted = !quoted,
            b'@' if !quoted => last = Some(index),
            _ => {}
        }
    }

    last.filter(|_| !quoted)
}

fn is_ascii_atext(c: char) -> bool {
    c.is_ascii_alphanumeric() || (c.is_ascii() && "!#$%&'*+-/=?^_`{|}~".contains(c))
}

fn reorders_or_breaks_text(c: char) -> bool {
    c.is_control() || matches!(c, '\u{2028}' | '\u{2029}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

fn is_permitted_non_ascii(c: char, allow_utf8: bool) -> bool {
    allow_utf8 && !c.is_ascii() && !reorders_or_breaks_text(c)
}

pub fn is_valid_local_part(local: &str, allow_utf8: bool) -> bool {
    if local.is_empty() || local.len() > MAX_LOCAL_PART_LENGTH {
        return false;
    }

    if local.starts_with('"') {
        return is_valid_quoted_string(local, allow_utf8);
    }

    local.split('.').all(|atom| {
        !atom.is_empty() && atom.chars().all(|c| is_ascii_atext(c) || is_permitted_non_ascii(c, allow_utf8))
    })
}

fn is_valid_quoted_string(local: &str, allow_utf8: bool) -> bool {
    let Some(content) = local.strip_prefix('"').and_then(|rest| rest.strip_suffix('"')) else {
        return false;
    };

    let mut chars = content.chars();
    while let Some(c) = chars.next() {
        let (c, escaped) = match c {
            '\\' => match chars.next() {
                Some(next) => (next, true),
                None => return false,
            },
            _ => (c, false),
        };
        let valid = match c {
            '\t' | '"' => escaped,
            _ if c.is_ascii() => !c.is_ascii_control(),
            _ => is_permitted_non_ascii(c, allow_utf8),
        };
        if !valid {
            return false;
        }
    }

    true
}

pub fn normalize_domain(domain: &str, allow_utf8: bool) -> Option<Cow<'_, str>> {
    if domain.is_empty() || domain.chars().count() > MAX_DOMAIN_LENGTH {
        return None;
    }

    if domain.starts_with('[') {
        return is_valid_address_literal(domain).then_some(Cow::Borrowed(domain));
    }

    if domain.is_ascii() {
        return is_valid_host_name(domain).then(|| to_lower_case(domain.strip_suffix('.').unwrap_or(domain)));
    }

    if !allow_utf8 {
        return None;
    }

    let ascii =
        Uts46::new().to_ascii(domain.as_bytes(), AsciiDenyList::EMPTY, Hyphens::Allow, DnsLength::Ignore).ok()?;
    if !is_valid_host_name(&ascii) {
        return None;
    }

    let mut ascii = ascii.into_owned();
    ascii.make_ascii_lowercase();
    if ascii.ends_with('.') {
        ascii.pop();
    }

    Some(Cow::Owned(ascii))
}

fn to_lower_case(name: &str) -> Cow<'_, str> {
    if name.bytes().any(|b| b.is_ascii_uppercase()) {
        Cow::Owned(name.to_ascii_lowercase())
    } else {
        Cow::Borrowed(name)
    }
}

fn is_valid_address_literal(domain: &str) -> bool {
    let Some(inner) = domain.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) else {
        return false;
    };

    match inner.split_at_checked(5) {
        Some((tag, address)) if tag.eq_ignore_ascii_case("IPv6:") => address.parse::<Ipv6Addr>().is_ok(),
        _ => inner.parse::<Ipv4Addr>().is_ok(),
    }
}

pub fn is_valid_host_name(name: &str) -> bool {
    let name = name.strip_suffix('.').unwrap_or(name);
    !name.is_empty()
        && name.len() <= 253
        && name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
}
