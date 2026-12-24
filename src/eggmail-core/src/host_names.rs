use idna::AsciiDenyList;
use idna::uts46::{DnsLength, Hyphens, Uts46};

const MAX_INPUT_LENGTH: usize = 4 * 1024;
const MAX_LENGTH: usize = 253;
const MAX_LABEL_LENGTH: usize = 63;

pub fn normalize(name: &str) -> Option<String> {
    if name.len() > MAX_INPUT_LENGTH {
        return None;
    }

    let name = name.trim();
    let name = name.strip_suffix('.').unwrap_or(name);
    let host = if name.is_ascii() {
        name.to_ascii_lowercase()
    } else {
        let ascii = Uts46::new().to_ascii(name.as_bytes(), AsciiDenyList::STD3, Hyphens::Allow, DnsLength::Ignore);
        ascii.ok()?.to_ascii_lowercase()
    };
    let is_host = host.len() <= MAX_LENGTH && host.split('.').all(is_host_label) && !ends_in_a_number(&host);
    is_host.then_some(host)
}

fn is_host_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= MAX_LABEL_LENGTH
        && !label.starts_with('-')
        && !label.ends_with('-')
        && label.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
}

fn ends_in_a_number(host: &str) -> bool {
    let last = host.rsplit('.').next().unwrap_or(host);
    let is_decimal = last.bytes().all(|byte| byte.is_ascii_digit());
    let is_hexadecimal =
        last.strip_prefix("0x").is_some_and(|digits| digits.bytes().all(|byte| byte.is_ascii_hexdigit()));
    is_decimal || is_hexadecimal
}
