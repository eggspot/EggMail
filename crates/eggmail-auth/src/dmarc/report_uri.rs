use eggmail_core::EmailAddress;

const MAX_LENGTH: usize = 1024;
const MAX_SIZE_DIGITS: usize = 15;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReportUri {
    pub uri: String,
    pub mail_address: Option<EmailAddress>,
    pub max_size: Option<u64>,
}

impl ReportUri {
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if text.len() > MAX_LENGTH {
            return None;
        }

        let (uri, max_size) = split_size(text);
        let (scheme, target) = uri.split_once(':')?;
        if !is_scheme(scheme) {
            return None;
        }

        let mail_address = if scheme.eq_ignore_ascii_case("mailto") {
            let address = target.split_once('?').map_or(target, |(address, _)| address);
            Some(EmailAddress::parse(&percent_decode(address)?, true).ok()?)
        } else if target.is_empty() || uri.contains(char::is_whitespace) {
            return None;
        } else {
            None
        };
        Some(Self { uri: uri.to_owned(), mail_address, max_size })
    }

    pub fn is_mailbox(&self) -> bool {
        self.mail_address.is_some()
    }

    pub fn mail_domain(&self) -> Option<&str> {
        self.mail_address.as_ref().map(EmailAddress::domain)
    }
}

fn split_size(text: &str) -> (&str, Option<u64>) {
    let sized = text.rsplit_once('!').and_then(|(uri, size)| Some((uri, parse_size(size)?)));
    sized.map_or((text, None), |(uri, size)| (uri, Some(size)))
}

fn parse_size(text: &str) -> Option<u64> {
    let digits = text.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    let unit_shift = match text[digits.len()..].to_ascii_lowercase().as_str() {
        "" => 0,
        "k" => 10,
        "m" => 20,
        "g" => 30,
        "t" => 40,
        _ => return None,
    };
    if digits.is_empty() || digits.len() > MAX_SIZE_DIGITS || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }

    digits.parse::<u64>().ok().map(|size| size.saturating_mul(1_u64 << unit_shift))
}

fn is_scheme(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic())
        && text.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

fn percent_decode(text: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let Some((&byte, after)) = rest.split_first() {
        let escaped = after.split_first_chunk::<2>().filter(|_| byte == b'%').and_then(|(digits, after)| {
            let value = u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
            digits[0].is_ascii_hexdigit().then_some((value, after))
        });
        let (value, after) = escaped.unwrap_or((byte, after));
        decoded.push(value);
        rest = after;
    }

    String::from_utf8(decoded).ok()
}
