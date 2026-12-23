use eggmail_dns::names::{is_same_or_below, normalize};

use crate::domains::names::is_address;

pub(crate) const EVERY_DOMAIN: &str = "*";
const SUBDOMAINS: &str = "*.";

pub(crate) fn normalize_pattern(text: &str) -> Option<String> {
    let text = text.trim();
    if text == EVERY_DOMAIN {
        return Some(EVERY_DOMAIN.to_owned());
    }

    match text.strip_prefix(SUBDOMAINS) {
        Some(suffix) => Some(format!("{SUBDOMAINS}{}", normalize_host(suffix)?)),
        None => normalize_host(text),
    }
}

pub(crate) fn normalize_host(text: &str) -> Option<String> {
    if is_address(text) {
        return None;
    }

    let name = normalize(text)?;
    name.split('.').all(is_host_label).then(|| name.into_owned())
}

pub(crate) fn suffix_of(pattern: &str) -> Option<&str> {
    pattern.strip_prefix(SUBDOMAINS)
}

pub(crate) fn do_overlap(one: &str, other: &str) -> bool {
    if one == EVERY_DOMAIN || other == EVERY_DOMAIN {
        return true;
    }

    let is_below = |name: &str, suffix: &str| name != suffix && is_same_or_below(name, suffix);
    match (suffix_of(one), suffix_of(other)) {
        (None, None) => one == other,
        (Some(one), Some(other)) => is_same_or_below(one, other) || is_same_or_below(other, one),
        (Some(suffix), None) => is_below(other, suffix),
        (None, Some(suffix)) => is_below(one, suffix),
    }
}

fn is_host_label(label: &str) -> bool {
    let is_allowed = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'-' | b'_');
    !label.is_empty() && label.bytes().all(is_allowed) && !label.starts_with('-') && !label.ends_with('-')
}

#[cfg(test)]
mod tests;
