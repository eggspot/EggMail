use std::net::IpAddr;

use eggmail_core::EmailAddress;
use eggmail_core::email_address::is_valid_host_name;

const MAX_DOMAIN_LENGTH: usize = 253;
const WILDCARD: &str = "*.";

pub fn normalize(text: &str) -> Option<String> {
    let trimmed = text.trim().trim_end_matches('.');
    if trimmed.is_empty() || trimmed.len() > MAX_DOMAIN_LENGTH {
        return None;
    }

    let address = EmailAddress::parse(&format!("postmaster@{trimmed}"), true).ok()?;
    let domain = address.domain();
    let is_domain =
        !address.is_address_literal() && domain.contains('.') && !domain.contains('_') && !is_address(domain);
    is_domain.then(|| domain.to_owned())
}

pub fn usable_host_name(text: &str) -> Option<String> {
    let name = lower_case_name(text);
    let is_usable = name.contains('.') && !name.contains('_') && !is_address(&name) && is_valid_host_name(&name);
    is_usable.then_some(name)
}

pub fn normalize_policy_mx(entry: &str) -> Option<String> {
    let name = entry.trim().to_ascii_lowercase();
    let host = name.strip_prefix(WILDCARD).unwrap_or(&name);
    let is_exact = usable_host_name(host).as_deref() == Some(host);
    is_exact.then(|| name.clone())
}

pub fn lower_case_name(text: &str) -> String {
    text.trim().trim_end_matches('.').to_ascii_lowercase()
}

pub(crate) fn is_address(name: &str) -> bool {
    name.parse::<IpAddr>().is_ok()
}
