const MAX_DOMAIN_LENGTH: usize = 253;
const MAX_SELECTOR_LENGTH: usize = 100;
const MAX_LABEL_LENGTH: usize = 63;

pub fn is_valid_domain(domain: &str) -> bool {
    domain.len() <= MAX_DOMAIN_LENGTH && domain.contains('.') && has_valid_labels(domain)
}

pub fn is_valid_selector(selector: &str) -> bool {
    selector.len() <= MAX_SELECTOR_LENGTH && has_valid_labels(selector)
}

pub fn is_identity_within(identity: &str, domain: &str) -> bool {
    identity_domain(identity).is_some_and(|identity_domain| {
        identity_domain.eq_ignore_ascii_case(domain) || is_subdomain(identity_domain, domain)
    })
}

fn is_subdomain(name: &str, parent: &str) -> bool {
    let suffix = name.len().checked_sub(parent.len() + 1).and_then(|start| name.get(start..));
    suffix.and_then(|suffix| suffix.strip_prefix('.')).is_some_and(|suffix| suffix.eq_ignore_ascii_case(parent))
}

pub(crate) fn identity_domain(identity: &str) -> Option<&str> {
    identity.rsplit_once('@').map(|(_, domain)| domain)
}

fn has_valid_labels(name: &str) -> bool {
    name.split('.').all(|label| {
        (1..=MAX_LABEL_LENGTH).contains(&label.len())
            && label.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
    })
}
