use eggmail_core::email_address::is_valid_host_name;
use memchr::memchr;

const MAX_LENGTH: usize = 253;
const MAX_LABEL_LENGTH: usize = 63;

pub fn normalize_expanded(expanded: &str) -> Option<String> {
    let name = expanded.strip_suffix('.').unwrap_or(expanded);
    let name = match name.len().checked_sub(MAX_LENGTH + 1) {
        None => name,
        Some(first_cut) => {
            let dot = memchr(b'.', &name.as_bytes()[first_cut..])?;
            &name[first_cut + dot + 1..]
        }
    };
    name.split('.').all(is_expanded_label).then(|| name.to_ascii_lowercase())
}

pub fn normalize_checked(domain: &str) -> Option<String> {
    let name = domain.strip_suffix('.').unwrap_or(domain);
    let has_numeric_top_label = name.rsplit('.').next().is_none_or(|label| label.bytes().all(|b| b.is_ascii_digit()));
    (is_valid_host_name(name) && !has_numeric_top_label).then(|| name.to_ascii_lowercase())
}

fn is_expanded_label(label: &str) -> bool {
    !label.is_empty() && label.len() <= MAX_LABEL_LENGTH && label.bytes().all(|b| b.is_ascii_graphic())
}
