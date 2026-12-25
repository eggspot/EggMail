use time::{OffsetDateTime, UtcOffset};

use crate::key_record::{InvalidKeyRecord, KeyRecord};

pub fn name(domain: &str, selector: &str) -> String {
    format!("{selector}._domainkey.{}", domain.trim().trim_end_matches('.'))
}

pub fn companion_selector(selector: &str) -> String {
    format!("{selector}-ed")
}

pub fn companion_value(public_key_base64: &str) -> String {
    format!("v=DKIM1; k=ed25519; p={public_key_base64}")
}

pub fn value(public_key_base64: &str) -> String {
    format!("v=DKIM1; k=rsa; p={public_key_base64}")
}

pub fn parse_value(text: &str) -> Result<KeyRecord, InvalidKeyRecord> {
    KeyRecord::parse(&join_quoted_strings(text))
}

pub fn join_quoted_strings(text: &str) -> String {
    if !text.contains('"') {
        return text.trim().to_owned();
    }

    let mut joined = String::with_capacity(text.len());
    let mut is_quoted = false;
    let mut characters = text.chars();
    while let Some(character) = characters.next() {
        match character {
            '"' => is_quoted = !is_quoted,
            '\\' if is_quoted => joined.push(characters.next().unwrap_or('\\')),
            _ if is_quoted => joined.push(character),
            _ => {}
        }
    }

    joined
}

pub fn suggest_selector(now: OffsetDateTime) -> String {
    let today = now.to_offset(UtcOffset::UTC).date();
    format!("egg{:04}{:02}", today.year(), u8::from(today.month()))
}
