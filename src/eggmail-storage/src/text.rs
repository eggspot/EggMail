use std::borrow::Cow;

use eggmail_core::EmailAddress;

use crate::error::{Result, StorageError};

pub fn is_storable(text: &str) -> bool {
    !text.contains('\0')
}

pub fn clean(text: &str) -> Cow<'_, str> {
    if is_storable(text) { Cow::Borrowed(text) } else { Cow::Owned(text.replace('\0', "\u{fffd}")) }
}

pub fn truncate(text: &str, max_bytes: usize) -> Option<&str> {
    (text.len() > max_bytes).then(|| &text[..text.floor_char_boundary(max_bytes)])
}

pub(crate) fn normalize_name(name: &str) -> String {
    name.trim().to_lowercase()
}

pub(crate) fn normalize_domain(domain: &str) -> String {
    domain.trim().trim_end_matches('.').to_lowercase()
}

pub(crate) fn parse_address(stored: &str) -> Result<EmailAddress> {
    if stored.is_empty() {
        return Ok(EmailAddress::null());
    }

    EmailAddress::parse(stored, true)
        .map_err(|_| StorageError::damaged(format!("Stored mailbox is not valid: {stored}")))
}

pub(crate) fn escape_like(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for character in text.chars() {
        if matches!(character, '\\' | '%' | '_') {
            escaped.push('\\');
        }

        escaped.push(character);
    }

    escaped
}
