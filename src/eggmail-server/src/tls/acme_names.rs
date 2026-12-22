use std::net::IpAddr;

use eggmail_core::host_names;

use crate::domains::names::lower_case_name;

const WILDCARD: &str = "*.";

pub fn is_wildcard(name: &str) -> bool {
    name.starts_with(WILDCARD)
}

pub fn normalize(name: &str) -> Result<String, String> {
    let text = name.trim().trim_end_matches('.').to_lowercase();
    let host = text.strip_prefix(WILDCARD).unwrap_or(&text);
    if host.is_empty() || host.contains('*') {
        return Err(format!(
            "'{name}' is not a host name (a wildcard is only allowed as the first label: *.example.com)."
        ));
    }

    if host.parse::<IpAddr>().is_ok() {
        return Err(format!("'{name}' is an IP address; ACME certificates here are issued for host names."));
    }

    let ascii = host_names::normalize(host).ok_or_else(|| format!("'{name}' is not a valid host name."))?;
    if !ascii.contains('.') {
        return Err(format!(
            "'{name}' has a single label; a certificate from a public CA needs a fully qualified host name such as \
             mail.example.com."
        ));
    }

    Ok(if is_wildcard(&text) { format!("{WILDCARD}{ascii}") } else { ascii })
}

pub fn normalize_all(names: &[String]) -> Result<Vec<String>, String> {
    let mut normalized = Vec::new();
    for name in names {
        let name = normalize(name)?;
        if !normalized.contains(&name) {
            normalized.push(name);
        }
    }

    Ok(normalized)
}

pub fn matches(certificate_name: &str, host: &str) -> bool {
    let (pattern, host) = (lower_case_name(certificate_name), lower_case_name(host));
    match pattern.strip_prefix(WILDCARD) {
        Some(parent) => host.split_once('.').is_some_and(|(label, rest)| !label.is_empty() && rest == parent),
        None => pattern == host,
    }
}

pub fn is_covered(certificate_names: &[String], ordered: &str) -> bool {
    let wanted = lower_case_name(ordered);
    certificate_names.iter().any(|name| {
        lower_case_name(name) == wanted || !is_wildcard(&wanted) && is_wildcard(name.trim()) && matches(name, &wanted)
    })
}
