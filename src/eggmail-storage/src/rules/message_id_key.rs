pub const MAX_BYTES: usize = 998;

pub fn normalize(header_value: &str) -> Option<String> {
    let id = bracketed(header_value).unwrap_or(header_value);
    let key: String = id.chars().filter(|character| !character.is_whitespace()).collect::<String>().to_lowercase();
    (1..=MAX_BYTES).contains(&key.len()).then_some(key)
}

fn bracketed(value: &str) -> Option<&str> {
    let (_, rest) = value.split_once('<')?;
    let (id, _) = rest.split_once('>')?;
    Some(id)
}
