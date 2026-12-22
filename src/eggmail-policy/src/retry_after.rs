use std::time::Duration;

const PHRASES: [&str; 11] = [
    "retry after",
    "retry in",
    "try again in",
    "try again after",
    "try again within",
    "again in",
    "come back in",
    "come back after",
    "please wait",
    "wait for",
    "wait",
];
const HEADER_LIKE_PHRASE: &str = "retry-after";
const LONGEST_HINT: Duration = Duration::from_secs(30 * 86_400);

pub fn hinted_delay(text: &str) -> Option<Duration> {
    let text = text.to_ascii_lowercase();
    let with_plain_seconds = amounts_after(&text, HEADER_LIKE_PHRASE).find_map(|rest| read_amount(rest, true));
    with_plain_seconds.or_else(|| {
        PHRASES.iter().find_map(|phrase| amounts_after(&text, phrase).find_map(|rest| read_amount(rest, false)))
    })
}

fn amounts_after<'a>(text: &'a str, phrase: &'a str) -> impl Iterator<Item = &'a [u8]> {
    text.match_indices(phrase).map(move |(start, _)| &text.as_bytes()[start + phrase.len()..])
}

fn read_amount(rest: &[u8], unit_is_optional: bool) -> Option<Duration> {
    const LONGEST_FILLER: usize = 16;
    const MAX_DIGITS: usize = 9;
    let filler = rest.iter().take(LONGEST_FILLER).position(u8::is_ascii_digit)?;
    if rest[..filler].iter().any(|byte| matches!(byte, b'.' | b'\n' | b'\r' | b',' | b';')) {
        return None;
    }

    let rest = &rest[filler..];
    let digits = rest.iter().take(MAX_DIGITS).take_while(|byte| byte.is_ascii_digit()).count();
    let amount = rest[..digits].iter().fold(0, |amount, digit| amount * 10 + u64::from(digit - b'0'));
    let rest = rest[digits..].trim_ascii_start();
    let unit = &rest[..rest.iter().take_while(|byte| byte.is_ascii_alphabetic()).count()];
    let seconds_per_unit = if unit.is_empty() && unit_is_optional { 1 } else { seconds_of(unit)? };
    Some(Duration::from_secs(amount * seconds_per_unit).min(LONGEST_HINT))
}

fn seconds_of(unit: &[u8]) -> Option<u64> {
    match unit {
        b"s" => Some(1),
        b"m" => Some(60),
        b"h" | b"hr" | b"hrs" => Some(3_600),
        b"d" => Some(86_400),
        _ if unit.starts_with(b"sec") => Some(1),
        _ if unit.starts_with(b"min") => Some(60),
        _ if unit.starts_with(b"hour") => Some(3_600),
        _ if unit.starts_with(b"day") => Some(86_400),
        _ => None,
    }
}
